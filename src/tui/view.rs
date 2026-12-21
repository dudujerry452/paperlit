use super::{
    data::{Location, Save, FAVORITES, UNGROUPED},
    App, JobKind, Overlay, Panel, Search, SHELVES,
};
use ratatui::{
    layout::{Constraint as C, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Clear, List, ListState, Paragraph, Wrap},
    Frame,
};

fn panel(title: impl Into<String>, focused: bool) -> Block<'static> {
    let color = if focused {
        Color::LightGreen
    } else {
        Color::DarkGray
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(color)
        .title(
            format!(" {} ", title.into())
                .fg(if focused { color } else { Color::Cyan })
                .bold(),
        )
}

fn list(f: &mut Frame, area: Rect, items: Vec<Line>, index: usize, active: bool) {
    let style = if active {
        Style::new().black().on_light_green().bold()
    } else {
        Style::new().white().on_dark_gray()
    };
    let list = List::new(items)
        .highlight_symbol("› ")
        .highlight_style(style);
    f.render_stateful_widget(
        list,
        area,
        &mut ListState::default().with_selected(Some(index)),
    );
}

fn popup(f: &mut Frame, w: u16, h: u16, title: &str) -> Rect {
    let a = f.area();
    let (w, h) = (w.min(a.width), h.min(a.height));
    let area = Rect::new((a.width - w) / 2, (a.height - h) / 2, w, h);
    let border = panel(title, true);
    let inner = border.inner(area);
    f.render_widget(Clear, area);
    f.render_widget(border, area);
    inner
}

fn paragraph(f: &mut Frame, area: Rect, text: Text, scroll: &mut usize) {
    let body = Paragraph::new(text).wrap(Wrap { trim: false });
    let max = body
        .line_count(area.width)
        .saturating_sub(area.height as usize);
    *scroll = (*scroll).min(max).min(u16::MAX as usize);
    f.render_widget(body.scroll((*scroll as u16, 0)), area);
}

fn overlay(f: &mut Frame, app: &mut App) {
    match &mut app.overlay {
        Some(Overlay::Help(scroll)) => {
            let mut lines = vec![
                Line::from("导航").cyan().bold(),
                "1–4 / Tab / h l  切换面板 · ↑↓ / j k  移动 · PgUp/Dn  翻页".into(),
                "Enter  选文献库 / 查看附件 / 打开附件 · R  刷新文献库".into(),
                "Esc  返回或取消查询 · q  退出 · ?  帮助".into(),
                Line::from("检索").cyan().bold(),
                "f 或 /  本地精确 · s  本地语义 · r  远端（Tab 切换来源）".into(),
                "g  存入远端缓存，不进入本地搜索".into(),
                "i  远端结果或缓存入本地文献库 · I  同时加星".into(),
                "c  加入或移出精选（不改变搜索范围，不删文献）".into(),
                "b  编辑文献备注（本地或缓存）· 清空后保存可删除".into(),
                "左栏：n 新建分组 · e 编辑组名和说明 · d 删除分组（y 确认）".into(),
                "a  加入或移出分组 · # 未分组 显示无分组的本地文献".into(),
                Line::from("打开").cyan().bold(),
                "o  选中附件 · p  PDF · m  Markdown / 笔记 / 报告".into(),
                "M  根据 PDF 重新生成 MD 并切换（保留原件）".into(),
                "U  恢复到上个版本（可逐次恢复）".into(),
                "P  重新拉取 PDF（缺失直接拉取；已有 PDF 需确认，保留旧版）".into(),
            ];
            for cmd in &app.commands.custom {
                lines.push(format!("{}  {}", cmd.key, cmd.label).into());
            }
            let area = popup(f, 72, lines.len() as u16 + 4, "快捷键 · ↑↓ 滚动 · Esc 返回");
            paragraph(f, area, lines.into(), scroll);
        }
        Some(Overlay::Input(mode, q)) => {
            let title = if matches!(mode, Search::Remote(_)) {
                format!("远端 · {} · Tab 换源", mode.label())
            } else {
                format!("本地{}搜索", mode.label())
            };
            let area = popup(f, 76, 4, &title);
            let query = Line::from(vec![
                Span::raw("/ ").light_green(),
                q.as_str().into(),
                Span::raw("▏").light_green(),
            ]);
            let shift = query.width().saturating_sub(area.width as usize);
            f.render_widget(Paragraph::new(query).scroll((0, shift as u16)), area);
            f.render_widget(
                Line::from("Enter 搜索 · Esc 取消").dark_gray(),
                Rect {
                    y: area.y + 1,
                    height: 1,
                    ..area
                },
            );
        }
        Some(Overlay::Remark(draft, cursor)) => {
            let title = format!("文献备注 · {}", app.rows[app.selected].id);
            let area = popup(f, 76, 5, &title);
            let [field, hints] = Layout::vertical([C::Length(1), C::Min(1)]).areas(area);
            let (before, after) = draft.split_at(*cursor);
            let shift = Span::raw(before)
                .width()
                .saturating_sub(field.width.saturating_sub(1) as usize);
            let line = Line::from(vec![
                before.into(),
                Span::raw("▏").light_green(),
                after.into(),
            ]);
            f.render_widget(Paragraph::new(line).scroll((0, shift as u16)), field);
            f.render_widget(
                Paragraph::new("← → 移动 · Del 清空 · Enter 保存（空白即删除）· Esc 取消")
                    .dark_gray()
                    .wrap(Wrap { trim: true }),
                hints,
            );
        }
        Some(Overlay::Group(form)) => {
            let title = if form.index.is_some() {
                "编辑分组"
            } else {
                "新建分组"
            };
            let area = popup(f, 68, 6, title);
            let [name, description, hints] =
                Layout::vertical([C::Length(1), C::Length(1), C::Min(1)]).areas(area);
            for (line, label, value, active) in [
                (name, "组名", form.name.as_str(), !form.editing_description),
                (
                    description,
                    "说明",
                    form.description.as_str(),
                    form.editing_description,
                ),
            ] {
                let [prefix, field] = Layout::horizontal([C::Length(6), C::Min(1)]).areas(line);
                let label = Line::from(format!("{label}: "));
                f.render_widget(if active { label.light_green() } else { label }, prefix);
                let text = Line::from(vec![
                    Span::raw(value),
                    Span::raw(if active { "▏" } else { "" }).light_green(),
                ]);
                let shift = text.width().saturating_sub(field.width as usize);
                f.render_widget(Paragraph::new(text).scroll((0, shift as u16)), field);
            }
            f.render_widget(
                Paragraph::new("Tab 切换 · Del 清空当前项 · Enter 保存 · Esc 取消")
                    .dark_gray()
                    .wrap(Wrap { trim: true }),
                hints,
            );
        }
        Some(Overlay::ConfirmPdf(_)) => {
            let area = popup(f, 68, 6, "重新拉取 PDF？");
            let [text, hints] = Layout::vertical([C::Length(1), C::Min(1)]).areas(area);
            f.render_widget(
                Line::from("该文献已有 PDF；新文件会另存，旧 PDF 和 Markdown 版本保留。"),
                text,
            );
            f.render_widget(
                Paragraph::new("如遇人机验证会弹出浏览器。\ny 确认重新拉取 · 其他键取消")
                    .wrap(Wrap { trim: true }),
                hints,
            );
        }
        Some(Overlay::DeleteGroup(i)) => {
            let group = &app.groups[*i];
            let area = popup(f, 66, 6, "删除分组？");
            let [name, hints] = Layout::vertical([C::Length(1), C::Min(1)]).areas(area);
            f.render_widget(
                Line::from(format!("# {}（{} 篇）", group.name, group.work_count)).yellow(),
                name,
            );
            f.render_widget(
                Paragraph::new("仅解除本组关系，保留文献和附件。\ny 确认删除 · 其他键取消")
                    .wrap(Wrap { trim: true }),
                hints,
            );
        }
        Some(Overlay::Membership(index)) => {
            let area = popup(
                f,
                64,
                app.groups.len().min(15) as u16 + 2,
                "分组 · Enter 加入或移出 · Esc 返回",
            );
            let row = &app.rows[app.selected];
            let items = app
                .groups
                .iter()
                .map(|g| {
                    let mark = if row.groups.contains(&g.name) {
                        "✓"
                    } else {
                        "·"
                    };
                    Line::from(format!("{mark} {}  {}", g.name, g.description))
                })
                .collect();
            list(f, area, items, *index, true);
        }
        None => {}
    }
}

pub(super) fn draw(f: &mut Frame, app: &mut App) {
    let screen = f.area();
    if screen.width < 40 || screen.height < 12 {
        f.render_widget(
            Paragraph::new("paperlit · 终端过小 (40×12) · q 退出"),
            screen,
        );
        return;
    }
    let [top, body, status, hints] =
        Layout::vertical([C::Length(1), C::Min(1), C::Length(1), C::Length(1)]).areas(screen);
    let caption = app.results.as_deref().unwrap_or_else(|| {
        SHELVES
            .get(app.shelf)
            .copied()
            .unwrap_or_else(|| &app.groups[app.shelf - SHELVES.len()].name)
    });
    f.render_widget(
        Line::from(vec![
            " paperlit ".black().on_cyan().bold(),
            format!("  {caption}").bold(),
        ]),
        top,
    );
    let wide = screen.width >= 100;
    let [left, main] =
        Layout::horizontal([C::Length(if wide { 23 } else { 0 }), C::Fill(1)]).areas(body);
    let [middle, right] = Layout::horizontal([C::Percentage(46), C::Fill(1)]).areas(main);
    let [detail, files] =
        Layout::vertical([C::Min(4), C::Length((body.height / 3).clamp(4, 8))]).areas(right);
    let areas = if screen.width < 72 {
        [body; 4]
    } else if !wide && app.focus == Panel::Library {
        [middle, middle, detail, files]
    } else {
        [left, middle, detail, files]
    };
    let active = |p| app.focus == p && app.overlay.is_none();
    for (p, area) in super::PANELS.into_iter().zip(areas) {
        if area.is_empty()
            || (screen.width < 72 && app.focus != p)
            || (!wide && app.focus == Panel::Library && p == Panel::Papers)
        {
            continue;
        }
        let focused = active(p);
        let n = app.rows.len();
        let title = match p {
            Panel::Library => "1 文献库 / 分组".into(),
            Panel::Papers => format!("2 文献  {}/{}", (app.selected + 1).min(n), n),
            Panel::Details => "3 详情".into(),
            Panel::Files => "4 附件".into(),
        };
        let border = panel(title, focused);
        let inner = border.inner(area);
        f.render_widget(border, area);
        match p {
            Panel::Library => {
                let mut rows = SHELVES.iter().map(|s| Line::from(*s)).collect::<Vec<_>>();
                rows.extend(
                    app.groups
                        .iter()
                        .map(|g| Line::from(format!("# {} ({})", g.name, g.work_count))),
                );
                list(f, inner, rows, app.shelf, focused);
            }
            Panel::Papers => {
                if n == 0 {
                    let hint = if app.results.is_some() {
                        "没有结果 · Esc 返回"
                    } else if app.shelf == FAVORITES {
                        "暂无精选 · 在本地文献库或远端缓存中按 c 加入精选"
                    } else if app.shelf == UNGROUPED {
                        "暂无未分组的本地文献"
                    } else {
                        "暂无文献 · / 本地搜索 · r 远端搜索"
                    };
                    f.render_widget(Paragraph::new(hint).wrap(Wrap { trim: true }), inner);
                    continue;
                }
                let height = inner.height as usize;
                let start = app
                    .selected
                    .saturating_sub(height / 2)
                    .min(n.saturating_sub(height));
                let rows = app.rows[start..]
                    .iter()
                    .take(height)
                    .map(|r| {
                        let date = r.year.map_or_else(|| "   —".into(), |y| y.to_string());
                        let star = if r.favorite { "★ " } else { "" };
                        Line::from(format!("{date}  {star}{}", r.title))
                    })
                    .collect();
                list(f, inner, rows, app.selected - start, focused);
            }
            Panel::Details => {
                if let Some(row) = app.rows.get(app.selected) {
                    let mut text = Text::from(Line::from(row.title.as_str()).bold());
                    text.push_line(Line::from(row.id.as_str()).cyan());
                    if !row.remark.is_empty() {
                        text.push_line(Line::from(vec![
                            Span::raw("备注: ").yellow(),
                            row.remark.as_str().into(),
                        ]));
                    }
                    text.push_line("");
                    text.extend(row.details.lines().map(Line::from));
                    text.push_line("");
                    text.extend(row.note.lines().map(Line::from));
                    paragraph(f, inner, text, &mut app.scroll);
                }
            }
            Panel::Files => {
                if let Some(row) = app.current() {
                    if row.files.is_empty() {
                        let hint = if row.location == Location::Remote {
                            "g 缓存 · i 入本地库"
                        } else {
                            "暂无 PDF 或 Markdown"
                        };
                        f.render_widget(Line::from(hint).yellow(), inner);
                    } else {
                        let files = row
                            .files
                            .iter()
                            .map(|(role, path)| {
                                let name = path.file_name().unwrap_or_default().to_string_lossy();
                                Line::from(format!("{role}  {name}"))
                            })
                            .collect();
                        list(f, inner, files, app.file, focused);
                    }
                }
            }
        }
    }
    let message = if !app.status.is_empty() {
        app.status.clone()
    } else if let Some(job) = &app.job {
        match job.kind {
            JobKind::Save(Save::Cache) => "正在缓存…  可继续浏览".into(),
            JobKind::Save(_) => "正在入库…  可继续浏览".into(),
            JobKind::Markdown(crate::versions::Change::Regenerate) => {
                "正在根据 PDF 重新生成 MD…".into()
            }
            JobKind::Markdown(_) => "正在恢复上个版本…".into(),
            JobKind::FetchPdf => "正在重新拉取 PDF…  如弹出浏览器请完成验证 · Esc 取消".into(),
            JobKind::Search => "正在搜索…  Esc 取消".into(),
        }
    } else if app.focus == Panel::Library && app.shelf >= SHELVES.len() {
        app.groups[app.shelf - SHELVES.len()].description.clone()
    } else {
        app.current()
            .and_then(|r| r.files.get(app.file))
            .map(|(_, p)| p.display().to_string())
            .unwrap_or_default()
    };
    f.render_widget(Line::from(message).yellow(), status);
    let local = match app.focus {
        Panel::Library => "n 新建组 · e 编辑组 · d 删除组 · Enter 选库",
        Panel::Files => "Enter 打开 · M 重生成 MD · U 恢复上版",
        Panel::Details => "↑↓ 滚动",
        Panel::Papers => {
            if app
                .current()
                .is_some_and(|r| r.location == Location::Remote)
            {
                "g 缓存 · i 入本地库 · I 入库并精选"
            } else if app.current().is_some_and(|r| r.location == Location::Cache) {
                "i 入本地库 · I 入库并精选 · b 备注 · c 星标 · P 拉取 PDF · M 重生成 MD"
            } else if app.current().is_some_and(|r| r.favorite) {
                "c 移出精选 · a 分组 · b 备注 · P 拉取 PDF · M 重生成 MD"
            } else {
                "c 加入精选 · a 分组 · b 备注 · P 拉取 PDF · M 重生成 MD"
            }
        }
    };
    f.render_widget(Line::from(format!(" {local} · ? 帮助 · q 退出 · Tab 切换 · f 精确 · s 语义 · r 远端 · o 打开 · p PDF · m MD")).cyan(),hints);
    overlay(f, app);
}
