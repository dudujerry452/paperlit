use super::{
    data::{Location, Save, FAVORITES, UNGROUPED},
    App, JobKind, Overlay, Panel, Screen, Search, SettingKey, SETTINGS, SHELVES,
};
use crate::config;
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
                Line::from("导航与搜索").cyan().bold(),
                "1–4 / Tab / h l  切换面板 · j k / ↑↓ 移动 · PgUp/Dn 翻页".into(),
                "Home / End 或 G  首尾 · R 刷新 · Esc 返回或取消 · q 退出".into(),
                "f 或 / 精确 · s 语义 · r 远端（输入时 Tab 换源）".into(),
                Line::from("1 文献库与分组").cyan().bold(),
                "Enter 选库 · n 新建 · e 编辑 · d 删除分组（y 确认）".into(),
                Line::from("2 文献：n 新建 · e 编辑本地 · d 归档本地或缓存")
                    .cyan()
                    .bold(),
                Line::from("2 文献 · 3 详情").cyan().bold(),
                "本地或缓存：c 星标 · b 备注 · a 分组 · Enter 查看附件".into(),
                "远端：g 缓存 · 远端或缓存：i 入库 · I 入库并精选".into(),
                Line::from("4 附件").cyan().bold(),
                "Enter 打开或重建缺失项 · o 只打开 · p PDF / m MD（2–4）".into(),
                "n 添加 · e 替换用户附件 · d 解除关联（y 确认，保留文件）".into(),
                "P 拉取 PDF · D 拉取远端 Markdown（已有时 y 确认）".into(),
                "M 从 PDF 生成 Markdown（缺 PDF 先拉取）· U 恢复上版".into(),
            ];
            for cmd in &app.commands.custom {
                let scope = if cmd.key == 'v' {
                    "4 附件"
                } else {
                    "自定义"
                };
                lines.push(format!("{} {} · {scope}", cmd.key, cmd.label).into());
            }
            lines.push(Line::from("5 设置").cyan().bold());
            lines.push("Enter 编辑或切换 · R 重读 · Esc 或 1–4 返回".into());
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
        Some(Overlay::Work(form)) => {
            let editing = form.original.is_some();
            let area = popup(
                f,
                74,
                9,
                if editing {
                    "编辑文献"
                } else {
                    "新建本地文献"
                },
            );
            let [title, authors, year, kind, hint] = Layout::vertical([
                C::Length(1),
                C::Length(1),
                C::Length(1),
                C::Length(1),
                C::Min(1),
            ])
            .areas(area);
            for (i, (line, label)) in [(title, "标题*"), (authors, "作者"), (year, "年份")]
                .into_iter()
                .enumerate()
            {
                let [prefix, field] = Layout::horizontal([C::Length(8), C::Min(1)]).areas(line);
                let active = form.active == i;
                let label = Line::from(format!("{label}:"));
                f.render_widget(if active { label.light_green() } else { label }, prefix);
                let value = &form.fields[i];
                if active {
                    let (left, right) = value.split_at(form.cursor);
                    let shift = Span::raw(left)
                        .width()
                        .saturating_sub(field.width.saturating_sub(1) as usize);
                    let line = Line::from(vec![
                        left.into(),
                        Span::raw("▏").light_green(),
                        right.into(),
                    ]);
                    f.render_widget(Paragraph::new(line).scroll((0, shift as u16)), field);
                } else {
                    f.render_widget(Line::from(value.as_str()), field);
                }
            }
            let name = match form.kind {
                crate::model::Kind::Note => "笔记",
                crate::model::Kind::Paper => "论文",
            };
            let how = if editing {
                "类型不可更改"
            } else {
                "空格切换"
            };
            let line = Line::from(format!("类型:   {name}（{how}）"));
            f.render_widget(
                if form.active == 3 {
                    line.light_green()
                } else {
                    line
                },
                kind,
            );
            let tips = "只需标题 · 多位作者用分号隔开 · 年份可留空\nTab 切换 · Del 清空 · Enter 保存 · Esc 取消";
            f.render_widget(
                Paragraph::new(tips).wrap(Wrap { trim: true }).dark_gray(),
                hint,
            );
        }
        Some(Overlay::Archive(work)) => {
            let title = if work.status == "remote-cache" {
                "删除远端缓存？"
            } else {
                "删除本地文献？"
            };
            let area = popup(f, 72, 9, title);
            let [name, id, hint] =
                Layout::vertical([C::Length(1), C::Length(1), C::Min(1)]).areas(area);
            f.render_widget(Line::from(work.title.as_str()).bold(), name);
            f.render_widget(
                Line::from(format!("{} · {} 个附件", work.work_id, work.files.len())).cyan(),
                id,
            );
            let warning = if work.origin.starts_with("remote:") {
                "归档后无法直接恢复或再次缓存同一来源的条目。"
            } else {
                "归档后无法在界面中直接恢复。"
            };
            let text = format!("从列表和检索中隐藏，保留文件、备注、星标和分组关系。\n{warning}\ny 确认归档 · 其他键取消");
            f.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), hint);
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
        Some(Overlay::Setting(key, draft, cursor)) => {
            let area = popup(f, 76, 5, &format!("设置 · {}", key.label()));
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
                Paragraph::new("Enter 保存 · Esc 取消 · Del 清空（留空可恢复默认/交给下一层）")
                    .dark_gray()
                    .wrap(Wrap { trim: true }),
                hints,
            );
        }
        Some(Overlay::AttachPath(draft, cursor)) => {
            let area = popup(f, 76, 5, "添加用户附件");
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
                Paragraph::new("输入本机路径（支持 ~），Enter 复制到文献库 · Esc 取消")
                    .dark_gray()
                    .wrap(Wrap { trim: true }),
                hints,
            );
        }
        Some(Overlay::ReplacePath(_file_id, label, draft, cursor)) => {
            let area = popup(f, 76, 5, &format!("替换用户附件 · {label}"));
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
                Paragraph::new("Enter 复制新附件并替换关联，旧文件保留 · Esc 取消")
                    .dark_gray()
                    .wrap(Wrap { trim: true }),
                hints,
            );
        }
        Some(Overlay::DeleteFile {
            label, official, ..
        }) => {
            let area = popup(f, 68, 6, "删除附件？");
            let [name, hints] = Layout::vertical([C::Length(1), C::Min(1)]).areas(area);
            f.render_widget(Line::from(label.as_str()).yellow(), name);
            let note = if *official {
                "只解除附件关联，磁盘文件保留；该官方字段缺失后可在附件面板按 Enter 重建。\ny 确认删除 · 其他键取消"
            } else {
                "用户附件删除后不会自动重建；只解除关联，磁盘原文件保留。\ny 确认删除 · 其他键取消"
            };
            f.render_widget(Paragraph::new(note).wrap(Wrap { trim: true }), hints);
        }
        Some(Overlay::ConfirmReport(_)) => {
            let area = popup(f, 64, 6, "重新拉取远端 Markdown？");
            f.render_widget(
                Paragraph::new("已有远端报告。内容变化时保留旧文件，不改 PDF 和本地生成的 Markdown。\ny 确认重新拉取 · 其他键取消")
                    .wrap(Wrap { trim: true }),
                area,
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

fn setting_value(app: &App, key: SettingKey) -> String {
    match key {
        SettingKey::ChromePath => app
            .settings
            .chrome_path
            .value
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "未设置".into()),
        SettingKey::BrowserTimeout => format!("{} 秒", app.settings.browser_timeout.value),
        SettingKey::RemoteSource => app.settings.remote_source.value.clone(),
        SettingKey::GrabDir => app.settings.grab_dir.value.display().to_string(),
        SettingKey::AllowBrowser => if app.settings.allow_browser.value {
            "允许"
        } else {
            "关闭"
        }
        .into(),
    }
}

fn setting_origin(app: &App, key: SettingKey) -> config::Origin {
    match key {
        SettingKey::ChromePath => app.settings.chrome_path.origin,
        SettingKey::BrowserTimeout => app.settings.browser_timeout.origin,
        SettingKey::RemoteSource => app.settings.remote_source.origin,
        SettingKey::GrabDir => app.settings.grab_dir.origin,
        SettingKey::AllowBrowser => app.settings.allow_browser.origin,
    }
}

fn display_width(text: &str) -> usize {
    text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

fn pad_label(text: &str, width: usize) -> String {
    let padding = width.saturating_sub(display_width(text));
    format!("{text}{}", " ".repeat(padding))
}

fn draw_settings(f: &mut Frame, area: Rect, app: &App) {
    let border = panel("5 设置", app.overlay.is_none());
    let inner = border.inner(area);
    f.render_widget(border, area);
    let [items_area, detail_area] =
        Layout::vertical([C::Length(SETTINGS.len() as u16 + 1), C::Min(1)]).areas(inner);
    let items = SETTINGS
        .iter()
        .map(|key| {
            let value = setting_value(app, *key);
            let origin = setting_origin(app, *key).label();
            Line::from(vec![
                Span::raw(pad_label(key.label(), 18)),
                Span::raw(value).white(),
                Span::raw(format!("  [{origin}]")).dark_gray(),
            ])
        })
        .collect();
    list(
        f,
        items_area,
        items,
        app.settings_selected,
        app.overlay.is_none(),
    );
    let selected = SETTINGS[app.settings_selected.min(SETTINGS.len() - 1)];
    let mut text = Vec::new();
    match selected {
        SettingKey::ChromePath => {
            if let Some(path) = &app.settings.chrome_path.value {
                match config::validate_chrome_path(path) {
                    Ok(()) => text.push(Line::from("✓ 文件存在且可执行").green()),
                    Err(reason) => {
                        text.push(Line::from(format!("✗ {reason}：{}", path.display())).red())
                    }
                }
            } else {
                text.push(Line::from("未设置：需要真实 Chrome 的 PDF 拉取会失败").yellow());
            }
            text.push(Line::from(
                "用于 Cloudflare 等需要真实 Chrome 的 PDF 拉取；留空可回退到 Nix 默认。",
            ));
        }
        SettingKey::BrowserTimeout => {
            text.push(Line::from(
                "等待人工验证的最多秒数；0 表示不等待，修改后立即用于后续拉取。",
            ));
        }
        SettingKey::RemoteSource => {
            text.push(Line::from(format!(
                "按 r 远端检索时的初始来源；可用：{}",
                crate::remote::CHOICES.join("、")
            )));
        }
        SettingKey::GrabDir => {
            text.push(Line::from("grab 的默认输出目录；留空恢复内置默认值。"));
        }
        SettingKey::AllowBrowser => {
            text.push(Line::from(
                "关闭后，需要 Cloudflare 或登录验证的 PDF 拉取直接失败，不弹浏览器。",
            ));
        }
    }
    if setting_origin(app, selected) == config::Origin::Env {
        text.push(
            Line::from("当前由环境变量覆盖；保存会写入用户配置，但暂时仍使用环境变量。").yellow(),
        );
    }
    text.push(Line::from(""));
    text.push(Line::from("只读信息").cyan().bold());
    text.push(Line::from(format!(
        "用户配置: {}",
        app.settings.user_path.display()
    )));
    text.push(Line::from(format!(
        "Nix 默认: {}",
        app.settings.system_path.display()
    )));
    text.push(Line::from(format!(
        "数据目录: {}",
        app.cfg.data_dir.display()
    )));
    text.push(Line::from(format!(
        "数据库: {}",
        app.cfg.db_path().display()
    )));
    text.push(Line::from(format!(
        "模型目录: {}",
        app.cfg
            .model_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "（未设置）".into())
    )));
    text.push(Line::from(format!(
        "浏览器会话缓存: {}",
        app.settings.browser_cache.display()
    )));
    let mut scroll = 0;
    paragraph(f, detail_area, Text::from(text), &mut scroll);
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
    let caption = if app.screen == Screen::Settings {
        "设置"
    } else {
        app.results.as_deref().unwrap_or_else(|| {
            SHELVES
                .get(app.shelf)
                .copied()
                .unwrap_or_else(|| &app.groups[app.shelf - SHELVES.len()].name)
        })
    };
    f.render_widget(
        Line::from(vec![
            " paperlit ".black().on_cyan().bold(),
            format!("  {caption}").bold(),
        ]),
        top,
    );
    if app.screen == Screen::Settings {
        draw_settings(f, body, app);
        f.render_widget(
            Line::from(if app.status.is_empty() {
                String::new()
            } else {
                app.status.clone()
            })
            .yellow(),
            status,
        );
        f.render_widget(
            Line::from(" Enter 编辑/切换 · j/k 选择 · Esc 返回 · 1–4 切换面板 · R 重新读取 · ? 帮助 · q 退出")
                .cyan(),
            hints,
        );
        overlay(f, app);
        return;
    }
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
                        "暂无文献 · 2 文献按 n 新建 · / 本地搜索 · r 远端搜索"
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
                            "在 2 或 3 按 g 缓存 · i 入本地库"
                        } else {
                            "暂无附件 · n 添加用户附件"
                        };
                        f.render_widget(Line::from(hint).yellow(), inner);
                    } else {
                        let files = row
                            .files
                            .iter()
                            .map(|slot| match &slot.file {
                                Some(file) => {
                                    let name =
                                        file.path.file_name().unwrap_or_default().to_string_lossy();
                                    Line::from(format!("{}  {name}", slot.kind.label()))
                                }
                                None => {
                                    let action = match slot.kind {
                                        crate::attachments::AttachmentKind::PdfPull
                                        | crate::attachments::AttachmentKind::MdPull => "拉取",
                                        crate::attachments::AttachmentKind::MdGenerated => "生成",
                                        crate::attachments::AttachmentKind::User => "添加",
                                    };
                                    Line::from(format!(
                                        "{}  缺失 · Enter {action}",
                                        slot.kind.label()
                                    ))
                                    .yellow()
                                }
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
            JobKind::MarkdownPull => "正在重新拉取 Markdown pull…".into(),
            JobKind::FetchPdf => "正在重新拉取 PDF…  如弹出浏览器请完成验证 · Esc 取消".into(),
            JobKind::Search => "正在搜索…  Esc 取消".into(),
        }
    } else if app.focus == Panel::Library && app.shelf >= SHELVES.len() {
        app.groups[app.shelf - SHELVES.len()].description.clone()
    } else {
        app.current()
            .and_then(|r| r.files.get(app.file))
            .map(|slot| match &slot.file {
                Some(file) => file.path.display().to_string(),
                None => format!("{} · 缺失（Enter 重建）", slot.kind.label()),
            })
            .unwrap_or_default()
    };
    f.render_widget(Line::from(message).yellow(), status);
    let row = app.current();
    let attachment_keys;
    let local = match app.focus {
        Panel::Library if app.shelf < SHELVES.len() => "Enter 选库 · n 新建组",
        Panel::Library => "Enter 选组 · n 新建 · e 编辑 · d 删除",
        Panel::Papers if row.is_none() => "n 新建文献 · / 精确 · s 语义 · r 远端",
        _ if row.is_none() => "/ 精确 · s 语义 · r 远端",
        Panel::Files if row.is_some_and(|r| r.location == Location::Remote) => {
            "2 返回文献列表 · 请先缓存或入库"
        }
        Panel::Files => {
            let slot = row.and_then(|r| r.files.get(app.file));
            let edit = match slot {
                None => "n 添加附件",
                Some(s) if s.is_missing() => "Enter 重建 · n 添加",
                Some(s) if !s.kind.is_official() => "Enter 打开 · n 添加 · e 替换 · d 删除",
                _ => "Enter 打开 · n 添加 · d 删除",
            };
            let viewer = app
                .commands
                .custom
                .iter()
                .find(|cmd| cmd.key == 'v' && slot.is_some_and(|s| !s.is_missing()))
                .map(|cmd| format!(" · v {}", cmd.label))
                .unwrap_or_default();
            attachment_keys = format!("{edit}{viewer} · P 拉 PDF · D 拉 MD · M 生成 · U 恢复");
            &attachment_keys
        }
        Panel::Papers if row.is_some_and(|r| r.location == Location::Local) => {
            "n 新建 · e 编辑 · d 删除 · Enter 附件 · c 星标 · b 备注 · a 分组 · p PDF · m MD"
        }
        Panel::Papers if row.is_some_and(|r| r.location == Location::Cache) => {
            "n 新建 · d 删除缓存 · i 入库 · I 入库并精选 · Enter 附件 · c 星标 · b 备注 · a 分组"
        }
        Panel::Papers | Panel::Details => match row.map(|r| r.location) {
            Some(Location::Remote) => "g 缓存 · i 入库 · I 入库并精选",
            Some(Location::Cache) => {
                "Enter 附件 · i 入库 · I 入库并精选 · c 星标 · b 备注 · a 分组"
            }
            _ => "Enter 附件 · c 星标 · b 备注 · a 分组 · p PDF · m MD · / 精确 · s 语义 · r 远端",
        },
    };
    let mut hint = String::from(" ? 帮助");
    for item in local.split(" · ") {
        if display_width(&hint) + 3 + display_width(item) > hints.width as usize {
            break;
        }
        hint.push_str(" · ");
        hint.push_str(item);
    }
    f.render_widget(Line::from(hint).cyan(), hints);
    overlay(f, app);
}
