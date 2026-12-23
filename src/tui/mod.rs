//! A focused panel plus an optional overlay (as in LazyGit's context stack).
//! Workers own their inputs. Only the event loop changes selection or draws.
mod commands;
mod data;
mod view;
mod works;

use crate::{
    attachments::AttachmentKind,
    config::{self, Config, Settings},
    groups::{self, GroupSummary},
    remote,
    versions::{self, Change},
};
use anyhow::{ensure, Context, Result};
pub(crate) use commands::launch;
use commands::Commands;
use data::{Location, Row, Save, Search, SHELVES};
use ratatui::{
    crossterm::{
        event::{self, Event, KeyCode as Key, KeyEventKind, KeyModifiers},
        execute,
        terminal::{enable_raw_mode, EnterAlternateScreen},
    },
    DefaultTerminal,
};
use std::{
    io::{self, IsTerminal},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Panel {
    Library,
    Papers,
    Details,
    Files,
}
const PANELS: [Panel; 4] = [Panel::Library, Panel::Papers, Panel::Details, Panel::Files];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Screen {
    Main,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SettingKey {
    ChromePath,
    BrowserTimeout,
    RemoteSource,
    GrabDir,
    AllowBrowser,
}

const SETTINGS: [SettingKey; 5] = [
    SettingKey::ChromePath,
    SettingKey::BrowserTimeout,
    SettingKey::RemoteSource,
    SettingKey::GrabDir,
    SettingKey::AllowBrowser,
];

impl SettingKey {
    fn label(self) -> &'static str {
        match self {
            Self::ChromePath => "Chrome 路径",
            Self::BrowserTimeout => "浏览器验证超时",
            Self::RemoteSource => "默认远端来源",
            Self::GrabDir => "抓取目录",
            Self::AllowBrowser => "弹出浏览器验证",
        }
    }
}

// All single-line editors use byte offsets at Unicode character boundaries.
fn edit_line(value: &mut String, cursor: &mut usize, key: Key) {
    match key {
        Key::Char(c) if !c.is_control() => {
            value.insert(*cursor, c);
            *cursor += c.len_utf8();
        }
        Key::Left | Key::Backspace if *cursor > 0 => {
            *cursor = value.floor_char_boundary(*cursor - 1);
            if key == Key::Backspace {
                value.remove(*cursor);
            }
        }
        Key::Right if *cursor < value.len() => *cursor = value.ceil_char_boundary(*cursor + 1),
        Key::Home => *cursor = 0,
        Key::End => *cursor = value.len(),
        Key::Delete => {
            value.clear();
            *cursor = 0;
        }
        _ => {}
    }
}

#[derive(Default)]
struct GroupForm {
    index: Option<usize>,
    name: String,
    description: String,
    editing_description: bool,
}

enum Overlay {
    Help(usize),
    Input(Search, String),
    Membership(usize),
    Group(GroupForm),
    Work(Box<works::Form>),
    Archive(Box<crate::model::Work>),
    DeleteGroup(usize),
    Remark(String, usize),
    ConfirmPdf(String),
    ConfirmReport(String),
    Setting(SettingKey, String, usize),
    AttachPath(String, usize),
    ReplacePath(String, String, String, usize),
    DeleteFile {
        work_id: String,
        file_id: String,
        label: String,
        official: bool,
    },
}
enum Done {
    Results(String, Vec<Row>, Vec<String>),
    Saved(usize, Box<Row>, Vec<String>),
    Markdown(Change, versions::Changed),
    MarkdownPull(String),
    Pdf(String, std::result::Result<remote::PdfFetchReport, String>),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Search,
    Save(Save),
    Markdown(Change),
    MarkdownPull,
    FetchPdf,
}
struct Job {
    rx: Receiver<Result<Done>>,
    // Closing the last writer cancels every source, including on refresh or quit.
    _keep_alive: io::PipeWriter,
    kind: JobKind,
}

struct App {
    cfg: Config,
    commands: Commands,
    screen: Screen,
    focus: Panel,
    overlay: Option<Overlay>,
    settings: Settings,
    settings_selected: usize,
    groups: Vec<GroupSummary>,
    shelf: usize,
    results: Option<String>,
    rows: Vec<Row>,
    selected: usize,
    file: usize,
    scroll: usize,
    status: String,
    job: Option<Job>,
}

impl App {
    fn new(cfg: Config, commands: Commands) -> Result<Self> {
        let groups = data::groups(&cfg)?;
        let rows = data::browse(&cfg, 0, &groups)?;
        let settings = config::settings()?;
        let mut app = Self {
            cfg,
            commands,
            screen: Screen::Main,
            focus: Panel::Papers,
            overlay: None,
            settings,
            settings_selected: 0,
            groups,
            rows,
            shelf: 0,
            results: None,
            selected: 0,
            file: 0,
            scroll: 0,
            status: String::new(),
            job: None,
        };
        app.select(0)?;
        Ok(app)
    }

    fn current(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }
    fn select(&mut self, index: usize) -> Result<()> {
        self.selected = index.min(self.rows.len().saturating_sub(1));
        self.file = 0;
        self.scroll = 0;
        if let Some(row) = self.rows.get_mut(self.selected) {
            row.load(&self.cfg)?;
            if row.files.first().is_some_and(|slot| slot.is_missing()) {
                if let Some(index) = row.files.iter().position(|slot| !slot.is_missing()) {
                    self.file = index;
                }
            }
        }
        Ok(())
    }

    fn browse(&mut self, shelf: usize) -> Result<()> {
        if let Some(job) = &self.job {
            ensure!(job.kind == JobKind::Search, "等待写入完成后再切换文献库");
            self.job = None;
        }
        let rows = data::browse(&self.cfg, shelf, &self.groups)?;
        self.results = None;
        self.shelf = shelf;
        self.rows = rows;
        self.select(0)
    }

    fn refresh(&mut self) -> Result<()> {
        let groups = data::groups(&self.cfg)?;
        let shelf = match self.shelf.checked_sub(SHELVES.len()) {
            Some(i) => groups
                .iter()
                .position(|g| g.group_id == self.groups[i].group_id)
                .map_or(0, |i| i + SHELVES.len()),
            None => self.shelf,
        };
        self.groups = groups;
        self.shelf = shelf;
        self.browse(shelf)
    }

    fn reload_settings(&mut self) -> Result<()> {
        self.settings = config::settings()?;
        self.settings_selected = self.settings_selected.min(SETTINGS.len() - 1);
        Ok(())
    }

    fn open_settings(&mut self) -> Result<()> {
        self.reload_settings()?;
        self.screen = Screen::Settings;
        self.overlay = None;
        self.status.clear();
        Ok(())
    }

    fn setting_draft(&self, key: SettingKey) -> String {
        match key {
            SettingKey::ChromePath => self
                .settings
                .chrome_path
                .value
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            SettingKey::BrowserTimeout => self.settings.browser_timeout.value.to_string(),
            SettingKey::RemoteSource => self.settings.remote_source.value.clone(),
            SettingKey::GrabDir => self.settings.grab_dir.value.display().to_string(),
            SettingKey::AllowBrowser => {
                if self.settings.allow_browser.value {
                    "true".into()
                } else {
                    "false".into()
                }
            }
        }
    }

    fn save_setting_draft(&mut self, key: SettingKey, raw: &str) -> Result<()> {
        match key {
            SettingKey::ChromePath => config::save_chrome_path(raw)?,
            SettingKey::BrowserTimeout => {
                let seconds: u64 = raw
                    .trim()
                    .parse()
                    .context("浏览器验证超时必须是 0–86400 的整数")?;
                ensure!(seconds <= 86_400, "浏览器验证超时必须在 0–86400 秒之间");
                config::save_browser_timeout(seconds)?;
            }
            SettingKey::RemoteSource => {
                let spec = remote::canonical_source(raw.trim())?;
                config::save_remote_source(&spec)?;
            }
            SettingKey::GrabDir => config::save_grab_dir(raw)?,
            SettingKey::AllowBrowser => {
                config::save_allow_browser(!matches!(raw.trim(), "false" | "0"))?
            }
        }
        self.reload_settings()?;
        Ok(())
    }

    fn toggle_allow_browser(&mut self) -> Result<()> {
        let enabled = !self.settings.allow_browser.value;
        config::save_allow_browser(enabled)?;
        self.reload_settings()?;
        self.status = format!(
            "已保存设置 · 弹出浏览器验证：{}",
            if enabled { "允许" } else { "关闭" }
        );
        Ok(())
    }

    fn start(
        &mut self,
        kind: JobKind,
        f: impl FnOnce(io::PipeReader) -> Result<Done> + Send + 'static,
    ) -> Result<()> {
        ensure!(self.job.is_none(), "任务进行中");
        let (tx, rx) = mpsc::channel();
        let (cancel, keep_alive) = io::pipe()?;
        std::thread::Builder::new()
            .name("paperlit-worker".into())
            .spawn(move || {
                let _ = tx.send(f(cancel));
            })?;
        self.job = Some(Job {
            rx,
            kind,
            _keep_alive: keep_alive,
        });
        Ok(())
    }

    fn poll(&mut self) -> Result<()> {
        let Some(job) = &self.job else { return Ok(()) };
        let message = job.rx.try_recv();
        if matches!(message, Err(TryRecvError::Empty)) {
            return Ok(());
        }
        self.job = None;
        match message.context("后台任务中断")?? {
            Done::Results(title, rows, mut statuses) => {
                statuses.sort_by_key(|s| !s.contains("timeout"));
                self.status = format!(
                    "{} 条结果 · Esc 返回文献库  {}",
                    rows.len(),
                    statuses.join(" · ")
                );
                self.rows = rows;
                self.results = Some(title);
                self.focus = Panel::Papers;
                self.select(0)?;
            }
            Done::Markdown(action, change) => {
                for row in self.rows.iter_mut().filter(|r| r.id == change.work_id) {
                    row.details.clear();
                    row.files.clear();
                }
                if self.current().is_some_and(|row| row.id == change.work_id) {
                    self.select(self.selected)?;
                    self.file = self
                        .current()
                        .and_then(|r| {
                            r.files.iter().position(|slot| {
                                slot.file.as_ref().map(|file| &file.path) == change.current.as_ref()
                            })
                        })
                        .unwrap_or(0);
                }
                let label = if action == Change::Restore {
                    "已恢复上个版本"
                } else {
                    "已根据 PDF 重新生成 MD"
                };
                let open = if change.current.is_some() {
                    "m 打开"
                } else {
                    "原先无 MD"
                };
                let undo = if change.can_restore {
                    " · U 恢复上版"
                } else {
                    ""
                };
                self.status = format!("{label} · {} · {open}{undo}", change.work_id);
            }
            Done::MarkdownPull(id) => {
                for row in self.rows.iter_mut().filter(|r| r.id == id) {
                    row.details.clear();
                    row.files.clear();
                }
                if self.current().is_some_and(|row| row.id == id) {
                    self.select(self.selected)?;
                    self.file = self
                        .current()
                        .and_then(|r| {
                            r.files
                                .iter()
                                .position(|s| s.kind == AttachmentKind::MdPull)
                        })
                        .unwrap_or(0);
                }
                self.status = format!("已重新拉取 Markdown pull · {id}");
            }
            Done::Pdf(id, result) => {
                for row in self.rows.iter_mut().filter(|r| r.id == id) {
                    row.details.clear();
                    row.files.clear();
                }
                if self.current().is_some_and(|row| row.id == id) {
                    self.select(self.selected)?;
                }
                self.status = match result {
                    Ok(report) => {
                        let mut text = format!("PDF 已重新拉取 · {}", report.work_id);
                        if let Some(md) = &report.md {
                            text.push_str(&format!(" · MD {}", md.display()));
                        }
                        for warning in report.warnings {
                            text.push_str(&format!(" · {warning}"));
                        }
                        if report.can_restore {
                            text.push_str(" · U 恢复上版");
                        }
                        text
                    }
                    Err(message) => format!("错误 · {message}"),
                };
            }
            Done::Saved(i, row, warnings) => {
                let cached = row.location == Location::Cache;
                let label = if cached {
                    "已存入远端缓存 · i 加入本地文献库"
                } else if row.favorite {
                    "已入本地文献库 · 已精选"
                } else {
                    "已入本地文献库"
                };
                self.status = format!("{label}  {}  {}", row.id, warnings.join("; "));
                // Browsing can move the selection, but saves lock the result list.
                if self.results.is_none() && self.shelf == data::CACHE && !cached {
                    self.rows.remove(i);
                    self.select(if i < self.selected {
                        self.selected - 1
                    } else {
                        self.selected
                    })?;
                } else {
                    self.rows[i] = *row;
                    if self.selected == i {
                        self.select(i)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn save(&mut self, target: Save) -> Result<()> {
        let row = self.current().context("请先选择一篇文献")?;
        let (index, id, from) = (self.selected, row.id.clone(), row.location);
        let cfg = self.cfg.clone();
        self.start(JobKind::Save(target), move |_| {
            let (row, warnings) = data::save(&cfg, &id, from, target)?;
            Ok(Done::Saved(index, Box::new(row), warnings))
        })
    }

    fn start_fetch_pdf(&mut self, id: String, force: bool) -> Result<()> {
        ensure!(self.job.is_none(), "任务进行中");
        let worker_id = id.clone();
        self.start(JobKind::FetchPdf, move |cancel| {
            let exe = std::env::current_exe()?;
            let mut cmd = Command::new(exe);
            cmd.arg("fetch-pdf-worker").arg(&worker_id);
            if force {
                cmd.arg("--force");
            }
            let output = cmd
                .stdin(cancel)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .output()?;
            let reply: std::result::Result<remote::PdfFetchReport, (i32, String)> =
                serde_json::from_slice(&output.stdout).context("PDF 拉取进程返回无效结果")?;
            Ok(Done::Pdf(id, reply.map_err(|(_, message)| message)))
        })
    }

    fn start_fetch_report(&mut self, id: String) -> Result<()> {
        let cfg = self.cfg.clone();
        self.start(JobKind::MarkdownPull, move |_| {
            let work = remote::refetch_markdown_pull(&cfg, &id)?;
            Ok(Done::MarkdownPull(work.work_id))
        })
    }

    fn markdown(&mut self, action: Change) -> Result<()> {
        let row = self.current().context("请先选择一篇文献")?;
        ensure!(row.location != Location::Remote, "请先缓存或入库");
        let id = row.id.clone();
        let cfg = self.cfg.clone();
        self.start(JobKind::Markdown(action), move |_| {
            Ok(Done::Markdown(action, versions::change(&cfg, &id, action)?))
        })
    }

    fn toggle_favorite(&mut self) -> Result<()> {
        ensure!(self.job.is_none(), "任务进行中");
        let row = self
            .rows
            .get_mut(self.selected)
            .context("请选择已入库文献")?;
        ensure!(
            row.location != Location::Remote,
            "请先按 g 缓存，或按 I 入库并精选"
        );
        let favorite = !row.favorite;
        data::set_favorite(&self.cfg, &row.id, favorite)?;
        row.favorite = favorite;
        self.status = if favorite {
            "已加入精选"
        } else {
            "已移出精选"
        }
        .into();
        if !favorite && self.results.is_none() && self.shelf == data::FAVORITES {
            self.rows.remove(self.selected);
            self.select(self.selected)?;
        }
        Ok(())
    }

    fn command(&self, key: char) -> Result<Action> {
        let row = self.current().context("请先选择一篇文献")?;
        let slot = match key {
            'p' => row
                .files
                .iter()
                .find(|slot| {
                    slot.file
                        .as_ref()
                        .is_some_and(|file| file.role == "pdf" && file.path.is_file())
                })
                .or_else(|| {
                    row.files
                        .iter()
                        .find(|slot| slot.file.as_ref().is_some_and(|file| file.role == "pdf"))
                }),
            'm' => row
                .files
                .iter()
                .filter_map(|slot| Some((slot, slot.file.as_ref()?)))
                .filter(|(_, file)| {
                    matches!(file.role.as_str(), "md" | "remote-report" | "note")
                        && file.path.is_file()
                })
                .min_by_key(|(_, file)| (file.role == "note", crate::read::priority(file)))
                .map(|(slot, _)| slot),
            _ => row.files.get(self.file),
        };
        let file = slot.and_then(|slot| slot.file.as_ref());
        let args = match key {
            'o' | 'p' | 'm' => {
                let (role, path) = file
                    .map(|file| (file.role.as_str(), file.path.as_path()))
                    .context("没有对应附件；缺失的官方附件可按 Enter 重建")?;
                ensure!(path.is_file(), "附件不存在: {}", path.display());
                if role == "pdf" {
                    &self.commands.pdf
                } else {
                    &self.commands.md
                }
            }
            _ => {
                &self
                    .commands
                    .custom
                    .iter()
                    .find(|c| c.key == key)
                    .context("未知命令")?
                    .args
            }
        };
        let cmd = commands::prepare(args, file.map(|f| f.path.as_path()), &row.id, &row.title)?;
        let desktop = matches!(key, 'o' | 'p' | 'm') && commands::desktop_opener(&cmd);
        Ok(if desktop {
            Action::Launch(cmd)
        } else {
            Action::Run(cmd)
        })
    }

    fn move_by(&mut self, delta: isize) -> Result<()> {
        let step = |i: usize, n: usize| i.saturating_add_signed(delta).min(n.saturating_sub(1));
        match self.focus {
            Panel::Library => self.browse(step(self.shelf, SHELVES.len() + self.groups.len()))?,
            Panel::Papers => self.select(step(self.selected, self.rows.len()))?,
            Panel::Files => {
                self.file = step(self.file, self.current().map_or(0, |r| r.files.len()))
            }
            Panel::Details => self.scroll = self.scroll.saturating_add_signed(delta),
        }
        Ok(())
    }

    fn work_dialog(&mut self, key: char) -> Result<()> {
        ensure!(self.job.is_none(), "任务进行中");
        let form = if key == 'n' {
            works::Form::new(None)?
        } else {
            let row = self.current().context("请先选择一篇文献")?;
            let work = works::selected(&self.cfg, row)?;
            if key == 'd' {
                self.overlay = Some(Overlay::Archive(Box::new(work)));
                return Ok(());
            }
            works::Form::new(Some(work))?
        };
        self.overlay = Some(Overlay::Work(Box::new(form)));
        Ok(())
    }

    fn group_dialog(&mut self, key: char) -> Result<()> {
        ensure!(self.job.is_none(), "任务进行中");
        self.overlay = Some(if key == 'n' {
            Overlay::Group(GroupForm::default())
        } else {
            let i = self
                .shelf
                .checked_sub(SHELVES.len())
                .context("内置文献库不能编辑或删除")?;
            let group = &self.groups[i];
            if key == 'd' {
                Overlay::DeleteGroup(i)
            } else {
                Overlay::Group(GroupForm {
                    index: Some(i),
                    name: group.name.clone(),
                    description: group.description.clone(),
                    editing_description: false,
                })
            }
        });
        Ok(())
    }

    fn reload_current(&mut self, file_index: Option<usize>) -> Result<()> {
        if let Some(row) = self.rows.get_mut(self.selected) {
            row.details.clear();
            row.files.clear();
        }
        self.select(self.selected)?;
        if let Some(index) = file_index {
            let n = self.current().map_or(0, |row| row.files.len());
            self.file = index.min(n.saturating_sub(1));
        }
        Ok(())
    }

    fn attachment_dialog(&mut self, key: char) -> Result<()> {
        ensure!(self.job.is_none(), "任务进行中");
        if key == 'n' {
            self.overlay = Some(Overlay::AttachPath(String::new(), 0));
            return Ok(());
        }
        let row = self.current().context("请先选择一篇文献")?;
        let slot = row.files.get(self.file).cloned().context("请先选择附件")?;
        let file = slot
            .file
            .as_ref()
            .context("官方附件已缺失，可按 Enter 重建")?;
        let name = file
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if key == 'e' {
            ensure!(
                slot.kind == crate::attachments::AttachmentKind::User,
                "{} 是官方附件，不能修改；请用拉取或生成操作",
                slot.kind.label()
            );
            self.overlay = Some(Overlay::ReplacePath(
                file.file_id.clone(),
                name,
                String::new(),
                0,
            ));
        } else if key == 'd' {
            self.overlay = Some(Overlay::DeleteFile {
                work_id: row.id.clone(),
                file_id: file.file_id.clone(),
                label: format!("{} · {}", slot.kind.label(), name),
                official: slot.kind.is_official(),
            });
        }
        Ok(())
    }

    fn rebuild_attachment(&mut self, kind: AttachmentKind) -> Result<()> {
        match kind {
            AttachmentKind::PdfPull => {
                ensure!(self.job.is_none(), "任务进行中");
                let id = self.current().context("请先选择一篇文献")?.id.clone();
                self.start_fetch_pdf(id, false)
            }
            AttachmentKind::MdPull => {
                let id = self.current().context("请先选择一篇文献")?.id.clone();
                self.start_fetch_report(id)
            }
            AttachmentKind::MdGenerated => self.markdown(Change::Regenerate),
            AttachmentKind::User => anyhow::bail!("用户附件缺失，请按 n 重新添加"),
        }
    }

    fn show_group(&mut self, id: Option<&str>) -> Result<()> {
        let groups = data::groups(&self.cfg)?;
        // Editing can change sort order. Never reuse the previous numeric index.
        self.shelf = groups
            .iter()
            .position(|g| Some(g.group_id.as_str()) == id)
            .map_or(data::UNGROUPED, |i| SHELVES.len() + i);
        self.groups = groups;
        self.browse(self.shelf)
    }

    fn save_group(&mut self, form: &GroupForm) -> Result<()> {
        ensure!(!form.name.trim().is_empty(), "组名不能为空");
        ensure!(!form.description.trim().is_empty(), "说明不能为空");
        let (label, id) = if let Some(i) = form.index {
            let group = &self.groups[i];
            groups::update(&self.cfg, group, &form.name, &form.description)?;
            ("已更新分组", group.group_id.clone())
        } else {
            let group = groups::add(&self.cfg, &form.name, &form.description)?;
            ("已新建分组", group.group_id)
        };
        self.status = format!("{label} · {}", form.name.trim());
        self.show_group(Some(&id))
    }

    fn overlay_key(&mut self, overlay: Overlay, key: Key) -> Result<()> {
        if key == Key::Esc {
            return Ok(());
        }
        let step = |i: usize| match key {
            Key::Char('k') | Key::Up => i.saturating_sub(1),
            Key::Char('j') | Key::Down => i + 1,
            _ => i,
        };
        self.overlay = Some(match overlay {
            Overlay::Help(i) => {
                if matches!(key, Key::Char('?' | 'q') | Key::Enter) {
                    return Ok(());
                }
                Overlay::Help(step(i))
            }
            Overlay::Input(mut mode, mut q) => {
                match key {
                    Key::Char(c) => q.push(c),
                    Key::Backspace => {
                        q.pop();
                    }
                    Key::Tab => {
                        if let Search::Remote(ref mut strategy) = mode {
                            let i = remote::CHOICES
                                .iter()
                                .position(|&s| s == strategy)
                                .map_or(0, |i| (i + 1) % remote::CHOICES.len());
                            *strategy = remote::CHOICES[i].into();
                        }
                    }
                    Key::Enter if !q.trim().is_empty() => {
                        let cfg = self.cfg.clone();
                        return self.start(JobKind::Search, move |cancel| {
                            let mut statuses = Vec::new();
                            let title = format!("{} · {q}", mode.label());
                            let rows = mode.run(&cfg, q.trim(), &cancel, &mut statuses)?;
                            Ok(Done::Results(title, rows, statuses))
                        });
                    }
                    _ => {}
                }
                Overlay::Input(mode, q)
            }
            Overlay::Remark(mut draft, mut cursor) => {
                match key {
                    Key::Enter => {
                        let row = &mut self.rows[self.selected];
                        let value = draft.trim();
                        if let Err(err) = data::set_remark(&self.cfg, row, value) {
                            self.status = format!("错误 · {err:#}");
                        } else {
                            row.remark = value.to_owned();
                            self.scroll = 0;
                            self.status = if value.is_empty() {
                                "已清除备注"
                            } else {
                                "已保存备注"
                            }
                            .into();
                            return Ok(());
                        }
                    }
                    _ => edit_line(&mut draft, &mut cursor, key),
                }
                Overlay::Remark(draft, cursor)
            }
            Overlay::Work(mut form) => {
                if key == Key::Enter {
                    match form.save(&self.cfg) {
                        Ok(id) => {
                            let new = form.original.is_none();
                            if new || self.results.is_some() {
                                // A new work is ungrouped, not necessarily part of the
                                // current filter. Search results may now be stale.
                                self.groups = data::groups(&self.cfg)?;
                                self.browse(0)?;
                            } else {
                                self.refresh()?;
                            }
                            if let Some(i) = self.rows.iter().position(|r| r.id == id) {
                                self.select(i)?;
                            }
                            let verb = if new {
                                "已新建文献"
                            } else {
                                "已更新文献"
                            };
                            self.status = format!("{verb} · {} · {id}", form.fields[0].trim());
                            return Ok(());
                        }
                        Err(err) => self.status = format!("错误 · {err:#}"),
                    }
                } else {
                    form.input(key);
                }
                Overlay::Work(form)
            }
            Overlay::Archive(work) => {
                if key == Key::Char('y') {
                    works::archive(&self.cfg, &work)?;
                    let index = self.selected;
                    self.refresh()?;
                    self.select(index)?;
                    let label = if work.status == "remote-cache" {
                        "远端缓存"
                    } else {
                        "文献"
                    };
                    self.status = format!("已归档{label} · {} · 文件保留", work.title);
                }
                return Ok(());
            }
            Overlay::Group(mut form) => {
                let value = if form.editing_description {
                    &mut form.description
                } else {
                    &mut form.name
                };
                match key {
                    Key::Tab | Key::BackTab | Key::Down | Key::Up => {
                        form.editing_description = !form.editing_description
                    }
                    Key::Char(c) => value.push(c),
                    Key::Backspace => {
                        value.pop();
                    }
                    Key::Delete => value.clear(),
                    Key::Enter if !form.editing_description && form.description.is_empty() => {
                        form.editing_description = true
                    }
                    Key::Enter => match self.save_group(&form) {
                        Ok(()) => return Ok(()),
                        Err(err) => self.status = format!("错误 · {err:#}"),
                    },
                    _ => {}
                }
                Overlay::Group(form)
            }
            Overlay::Setting(setting_key, mut draft, mut cursor) => {
                match key {
                    Key::Enter => match self.save_setting_draft(setting_key, &draft) {
                        Ok(()) => {
                            self.status = format!("已保存设置 · {}", setting_key.label());
                            return Ok(());
                        }
                        Err(err) => self.status = format!("错误 · {err:#}"),
                    },
                    _ => edit_line(&mut draft, &mut cursor, key),
                }
                Overlay::Setting(setting_key, draft, cursor)
            }
            Overlay::AttachPath(mut draft, mut cursor) => {
                match key {
                    Key::Enter => {
                        let id = match self.current() {
                            Some(row) => row.id.clone(),
                            None => {
                                self.status = "错误 · 请先选择一篇文献".into();
                                return Ok(());
                            }
                        };
                        let index = self.file;
                        match crate::attachments::add_user(&self.cfg, &id, &draft) {
                            Ok((_, saved)) => {
                                self.reload_current(Some(index))?;
                                if let Some(i) = self.current().and_then(|row| {
                                    row.files.iter().position(|slot| {
                                        slot.file
                                            .as_ref()
                                            .is_some_and(|file| file.file_id == saved.file_id)
                                    })
                                }) {
                                    self.file = i;
                                }
                                let name =
                                    saved.path.file_name().unwrap_or_default().to_string_lossy();
                                self.status = format!("已添加用户附件 · {name} · 已复制");
                                return Ok(());
                            }
                            Err(err) => self.status = format!("错误 · {err:#}"),
                        }
                    }
                    _ => edit_line(&mut draft, &mut cursor, key),
                }
                Overlay::AttachPath(draft, cursor)
            }
            Overlay::ReplacePath(file_id, label, mut draft, mut cursor) => {
                match key {
                    Key::Enter => {
                        let id = match self.current() {
                            Some(row) => row.id.clone(),
                            None => {
                                self.status = "错误 · 请先选择一篇文献".into();
                                return Ok(());
                            }
                        };
                        let index = self.file;
                        match crate::attachments::replace_user(&self.cfg, &id, &file_id, &draft) {
                            Ok((_, saved)) => {
                                self.reload_current(Some(index))?;
                                if let Some(i) = self.current().and_then(|row| {
                                    row.files.iter().position(|slot| {
                                        slot.file
                                            .as_ref()
                                            .is_some_and(|file| file.file_id == saved.file_id)
                                    })
                                }) {
                                    self.file = i;
                                }
                                let name =
                                    saved.path.file_name().unwrap_or_default().to_string_lossy();
                                self.status =
                                    format!("已替换用户附件 · {name} · 已复制，旧文件保留");
                                return Ok(());
                            }
                            Err(err) => self.status = format!("错误 · {err:#}"),
                        }
                    }
                    _ => edit_line(&mut draft, &mut cursor, key),
                }
                Overlay::ReplacePath(file_id, label, draft, cursor)
            }
            Overlay::DeleteFile {
                work_id,
                file_id,
                label,
                official,
            } => {
                if key == Key::Char('y') {
                    let index = self.file;
                    match crate::attachments::delete(&self.cfg, &work_id, &file_id) {
                        Ok(_) => {
                            self.reload_current(Some(index))?;
                            self.status = if official {
                                format!("已删除附件 · {label} · 文件保留 · 可按 Enter 重建")
                            } else {
                                format!("已删除附件 · {label} · 文件保留")
                            };
                        }
                        Err(err) => self.status = format!("错误 · {err:#}"),
                    }
                }
                return Ok(());
            }
            Overlay::ConfirmReport(id) => {
                if key == Key::Char('y') {
                    return self.start_fetch_report(id);
                }
                return Ok(());
            }
            Overlay::ConfirmPdf(id) => {
                if key == Key::Char('y') {
                    return self.start_fetch_pdf(id, true);
                }
                return Ok(());
            }
            Overlay::DeleteGroup(i) => {
                if key == Key::Char('y') {
                    let group = &self.groups[i];
                    groups::remove_selected(&self.cfg, group)?;
                    self.status = format!("已删除分组 · {} · 文献已保留", group.name);
                    self.show_group(None)?;
                }
                return Ok(());
            }
            Overlay::Membership(i) => {
                if key == Key::Enter {
                    let group = &self.groups[i];
                    let row = self.current().context("请选择文献")?;
                    let id = row.id.clone();
                    if row.groups.contains(&group.name) {
                        groups::remove_work(&self.cfg, &group.group_id, &id)?;
                        self.status = format!("已移出 {}", group.name);
                    } else {
                        groups::add_work(&self.cfg, &group.group_id, &id)?;
                        self.status = format!("已加入 {}", group.name);
                    }
                    if self.results.is_none() {
                        self.refresh()?;
                    } else {
                        self.groups = data::groups(&self.cfg)?;
                        self.shelf = self.shelf.min(SHELVES.len() + self.groups.len() - 1);
                    }
                    if let Some(i) = self.rows.iter().position(|r| r.id == id) {
                        self.rows[i].details.clear();
                        self.select(i)?;
                    }
                    return Ok(());
                }
                Overlay::Membership(step(i).min(self.groups.len() - 1))
            }
        });
        Ok(())
    }

    fn key(&mut self, key: Key) -> Result<Action> {
        self.status.clear();
        if let Some(overlay) = self.overlay.take() {
            self.overlay_key(overlay, key)?;
            return Ok(Action::Stay);
        }
        if self.screen == Screen::Settings {
            match key {
                Key::Char('q') => return Ok(Action::Quit),
                Key::Char('?') => self.overlay = Some(Overlay::Help(0)),
                Key::Char(c @ '1'..='4') => {
                    self.screen = Screen::Main;
                    self.focus = PANELS[c as usize - '1' as usize];
                }
                Key::Esc => self.screen = Screen::Main,
                Key::Char('5') => self.open_settings()?,
                Key::Char('j') | Key::Down => {
                    self.settings_selected = (self.settings_selected + 1).min(SETTINGS.len() - 1);
                }
                Key::Char('k') | Key::Up => {
                    self.settings_selected = self.settings_selected.saturating_sub(1);
                }
                Key::Home => self.settings_selected = 0,
                Key::End | Key::Char('G') => self.settings_selected = SETTINGS.len() - 1,
                Key::Char('R') => {
                    self.reload_settings()?;
                    self.status = "已重新读取设置".into();
                }
                Key::Enter => match SETTINGS[self.settings_selected] {
                    SettingKey::AllowBrowser => {
                        if let Err(err) = self.toggle_allow_browser() {
                            self.status = format!("错误 · {err:#}");
                        }
                    }
                    key => {
                        let draft = self.setting_draft(key);
                        let cursor = draft.len();
                        self.overlay = Some(Overlay::Setting(key, draft, cursor));
                    }
                },
                _ => {}
            }
            return Ok(Action::Stay);
        }
        let work_panel = matches!(self.focus, Panel::Papers | Panel::Details);
        let files = self.focus == Panel::Files;
        let location = self.current().map(|row| row.location);
        let p = self.focus as usize;
        match key {
            Key::Char('q') => return Ok(Action::Quit),
            Key::Char('?') => self.overlay = Some(Overlay::Help(0)),
            Key::Char('5') => self.open_settings()?,
            Key::Char(c @ '1'..='4') => self.focus = PANELS[c as usize - '1' as usize],
            Key::BackTab | Key::Char('h') | Key::Left => self.focus = PANELS[(p + 3) % 4],
            Key::Tab | Key::Char('l') | Key::Right => self.focus = PANELS[(p + 1) % 4],
            Key::Char('j') | Key::Down => self.move_by(1)?,
            Key::Char('k') | Key::Up => self.move_by(-1)?,
            Key::PageDown => self.move_by(10)?,
            Key::PageUp => self.move_by(-10)?,
            Key::Home => self.move_by(isize::MIN)?,
            Key::End | Key::Char('G') => self.move_by(isize::MAX)?,
            Key::Enter => match self.focus {
                Panel::Library => {
                    self.browse(self.shelf)?;
                    self.focus = Panel::Papers;
                }
                Panel::Papers | Panel::Details => self.focus = Panel::Files,
                Panel::Files => {
                    let missing = self
                        .current()
                        .and_then(|row| row.files.get(self.file))
                        .filter(|slot| slot.is_missing())
                        .map(|slot| slot.kind);
                    if let Some(kind) = missing {
                        self.rebuild_attachment(kind)?;
                    } else {
                        return self.command('o');
                    }
                }
            },
            Key::Char(c @ ('/' | 'f' | 's' | 'r')) => {
                ensure!(self.job.is_none(), "任务进行中");
                let mode = match c {
                    's' => Search::Semantic,
                    'r' => Search::Remote(self.settings.remote_source.value.clone()),
                    _ => Search::Find,
                };
                self.overlay = Some(Overlay::Input(mode, String::new()));
            }
            Key::Char(c @ ('n' | 'e' | 'd')) if self.focus == Panel::Papers => {
                self.work_dialog(c)?
            }
            Key::Char(c @ ('n' | 'e' | 'd')) if self.focus == Panel::Library => {
                self.group_dialog(c)?
            }
            Key::Char('n' | 'e' | 'd' | 'P' | 'D' | 'M' | 'U' | 'v')
                if files && location == Some(Location::Remote) =>
            {
                self.status = "请在 2 文献或 3 详情按 g 缓存或 i 入库".into();
            }
            Key::Char(c @ ('n' | 'e' | 'd')) if files => self.attachment_dialog(c)?,
            Key::Char('a') if work_panel => {
                ensure!(self.job.is_none(), "任务进行中");
                ensure!(
                    self.current()
                        .is_some_and(|r| r.location != Location::Remote),
                    "请选择已入库文献"
                );
                ensure!(!self.groups.is_empty(), "请按 1 进入左栏，再按 n 新建分组");
                self.overlay = Some(Overlay::Membership(0));
            }
            Key::Char('R') => self.refresh()?,
            Key::Char('g') if work_panel && location == Some(Location::Remote) => {
                self.save(Save::Cache)?
            }
            Key::Char(c @ ('i' | 'I'))
                if work_panel && matches!(location, Some(Location::Remote | Location::Cache)) =>
            {
                self.save(if c == 'i' {
                    Save::Local
                } else {
                    Save::LocalFavorite
                })?;
            }
            Key::Char('c') if work_panel => self.toggle_favorite()?,
            Key::Char('b') if work_panel => {
                ensure!(self.job.is_none(), "任务进行中");
                let row = self.current().context("请先选择一篇文献")?;
                ensure!(
                    row.location != Location::Remote,
                    "请先按 g 缓存或按 i 入库，再写备注"
                );
                self.overlay = Some(Overlay::Remark(row.remark.clone(), row.remark.len()));
            }
            Key::Char('D') if files => {
                ensure!(self.job.is_none(), "任务进行中");
                let row = self.current().context("请先选择一篇文献")?;
                let id = row.id.clone();
                if row.files.iter().any(|slot| {
                    slot.kind == AttachmentKind::MdPull
                        && slot.file.as_ref().is_some_and(|f| f.path.is_file())
                }) {
                    self.overlay = Some(Overlay::ConfirmReport(id));
                } else {
                    self.start_fetch_report(id)?;
                }
            }
            Key::Char('P') if files => {
                ensure!(self.job.is_none(), "任务进行中");
                let row = self.current().context("请先选择一篇文献")?;
                let id = row.id.clone();
                if row.has_pdf() {
                    self.overlay = Some(Overlay::ConfirmPdf(id));
                } else {
                    self.start_fetch_pdf(id, false)?;
                }
            }
            Key::Char('M') if files => self.markdown(Change::Regenerate)?,
            Key::Char('U') if files => self.markdown(Change::Restore)?,
            Key::Esc => {
                if self.job.as_ref().is_some_and(|j| j.kind == JobKind::Search) {
                    self.job = None;
                    self.status = "已取消搜索".into();
                } else if self
                    .job
                    .as_ref()
                    .is_some_and(|j| j.kind == JobKind::FetchPdf)
                {
                    self.job = None;
                    self.status = "已取消 PDF 拉取".into();
                } else if self.results.is_some() {
                    self.browse(self.shelf)?;
                }
                self.focus = Panel::Papers;
            }
            Key::Char(c @ ('p' | 'm')) if work_panel || files => return self.command(c),
            Key::Char('o') if files => return self.command('o'),
            Key::Char(c)
                if (files || c != 'v') && self.commands.custom.iter().any(|cmd| cmd.key == c) =>
            {
                return self.command(c)
            }
            _ => {}
        }
        Ok(Action::Stay)
    }
}

enum Action {
    Stay,
    Quit,
    Run(Command),
    Launch(Command),
}

pub(crate) fn run(cfg: Config) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "paperlit tui needs an interactive terminal"
    );
    let mut app = App::new(cfg, Commands::load()?)?;
    let mut terminal = ratatui::try_init()?;
    let result = event_loop(&mut terminal, &mut app);
    ratatui::try_restore()?;
    result
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    loop {
        if let Err(err) = app.poll() {
            app.status = format!("错误 · {err:#}");
        }
        terminal.draw(|frame| view::draw(frame, app))?;
        if app.job.is_some() && !event::poll(Duration::from_millis(120))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        let action = if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == Key::Char('c')
        {
            Ok(Action::Quit)
        } else {
            app.key(key.code)
        };
        match action {
            Ok(Action::Quit)
                if app
                    .job
                    .as_ref()
                    .is_some_and(|j| !matches!(j.kind, JobKind::Search | JobKind::FetchPdf)) =>
            {
                app.status = "等待后台任务完成，避免中断写入".into()
            }
            Ok(Action::Quit) => break,
            Ok(Action::Stay) => {}
            Err(e) => app.status = format!("错误 · {e:#}"),
            Ok(Action::Launch(cmd)) => {
                let name = cmd.get_program().to_string_lossy();
                app.status = match commands::detach(&cmd) {
                    Ok(()) => format!("已执行 {name}"),
                    Err(e) => format!("错误 · {name}: {e}"),
                };
            }
            Ok(Action::Run(mut cmd)) => {
                // Give interactive commands (e.g. a terminal editor) the real TTY.
                terminal.show_cursor()?;
                ratatui::try_restore()?;
                let exit = cmd.status();
                enable_raw_mode()?;
                execute!(io::stdout(), EnterAlternateScreen)?;
                terminal.clear()?;
                let name = cmd.get_program().to_string_lossy();
                app.status = match exit {
                    Ok(s) if s.success() => format!("已执行 {name}"),
                    Ok(s) => format!("错误 · {name}: {s}"),
                    Err(e) => format!("错误 · {name}: {e} · 检查 config.toml 和 settings.toml"),
                };
            }
        }
    }
    Ok(())
}
