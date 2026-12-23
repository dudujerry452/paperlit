# paperlit

本地优先的文献资产管理器。已完成：

- **M1**：catalog + 精确查询
- **M3**：PDF→Markdown + 分块 + ONNX 语义检索
- **M4**：原生远端检索（无需 orx）+ promote/curate + 来源审计
- **M5**：`paperlit` skill + 项目级 local-first 契约
- 热路径：`paperlit read "<query>" --path`

## Linux Release

从 [GitHub Releases](https://github.com/dudujerry452/paperlit/releases) 下载同版本的 `paperlit-v<版本>-x86_64-unknown-linux-gnu.tar.gz` 和 `.sha256`，在下载目录执行：

```sh
name=paperlit-v0.7.0-x86_64-unknown-linux-gnu
sha256sum -c "$name.tar.gz.sha256"
tar -xzf "$name.tar.gz"
"$name/bin/paperlit" --version
```

压缩包提供 glibc 版程序、转换脚本、MarkItDown、模型清单、许可证和 skill；不包含模型权重、个人配置或文献库。语义检索需要 ONNX Runtime 和模型；PDF 转换需要下方 Python 依赖及 `PAPERLIT_PDF2MD` 指向解压后的 `share/paperlit/scripts/pdf2md.py`。NixOS 的宿主 flake 负责安装这些依赖并校验下载，目标机无需编译 Rust。

GitHub Actions 在拉取请求、`main` 推送和版本标签上运行 Rust 与知网离线测试。发布时将 `vX.Y.Z` 标签指向已测试的 `main` 提交并推送标签；只有标签与 `Cargo.toml` 的版本相符且测试通过，才会构建、校验并发布归档及校验文件。升级到 v0.3.0 前请先备份 catalog 和附件，避免新版写入后仍用旧版写库，见[迁移说明](docs/cnki.md)。

本地打包时，维护者在干净的 x86_64 Linux 工作树运行 `scripts/release-linux.sh`（需要 Rust、Python 3.11+、patchelf、GNU tar 和 gzip），产物在 `target/dist/`。

唯一需求来源：`REQUIREMENTS.md`。模型与文档转换 spike 证据：`spike/SPIKE.md`。

## 环境

```sh
cd ~/paperlit
nix develop
```

devShell 提供：

- Rust 1.93、cargo、clippy、rustfmt、gcc
- `onnxruntime` 1.23（`ORT_DYLIB_PATH`）
- Python 3 + vendored MarkItDown 所需依赖（pdfminer.six、magika、bs4 等）
- `PAPERLIT_PDF2MD=.../scripts/pdf2md.py`，开发版也可自动定位仓库脚本。原生 PDF 依赖见下文。

常用命令：

```sh
cargo build
cargo test
cargo clippy --all-targets
cargo fmt --check
```

> `flake.lock` 当前把 nixpkgs 固定到本机 Nix store 中已有的
> `nixos-unstable` 快照（此环境访问 GitHub archive 超时）。网络可用时可在
> flake 里改回 `github:NixOS/nixpkgs/nixos-unstable` 并 `nix flake update`。

## 数据与模型

| 内容 | 路径 |
|---|---|
| catalog + FTS + chunks | `$PAPERLIT_DATA/catalog.db` |
| 默认数据目录 | `$XDG_DATA_HOME/paperlit`，否则 `~/.local/share/paperlit` |
| 派生 Markdown | `$PAPERLIT_DATA/text/<work_id>/*.md` |
| 附件面板导入的副本 | `$PAPERLIT_DATA/attachments/<work_id>/import-<随机标识>/<原文件名>` |
| 默认语料根 | `$PAPERLIT_ROOT`，否则数据目录下的 `library/`（默认 `~/.local/share/paperlit/library/`） |
| 模型 | `~/shared/paperlit/models/multilingual-e5-base/2026-11-25/` |
| 模型覆盖 | `PAPERLIT_MODEL_DIR` 或 `--model-dir` |
| 用户设置/外部命令 | `$XDG_CONFIG_HOME/paperlit/settings.toml`，默认 `~/.config/paperlit/settings.toml` |
| Home Manager 默认设置 | `$XDG_CONFIG_HOME/paperlit/config.toml`（只读，可用 `PAPERLIT_SYSTEM_CONFIG` 覆盖路径） |
| 浏览器会话/真实 Chrome profile | `$XDG_CACHE_HOME/paperlit/browser/` 或 `PAPERLIT_BROWSER_CACHE` |

模型目录包含 `model.onnx`（fp16，530 MB，768 维）、`tokenizer.json`、`model.json`、
`LICENSE`。`model-info` 会校验两个大文件的 SHA-256。

`ingest` 省略路径时扫描 `library/`。显式指定路径仍按原位置登记，不会复制文件。更改默认目录不会自动改写已有数据库中的附件路径。`~/papers` 作为旧语料保留，不移动、不删除、不改写原文件。

## 目录发现规则

- `<root>/pdf/**` → 只收 `.pdf`（递归）
- `<root>/md/**` → `.md` 全文
- `<root>/notes/**`、`<root>/inbox/**` → `.md` 笔记
- 忽略隐藏目录、`.git`、`target/`、`vendor/`，以及根目录的 `gptex/` 研究日志

`pdf/gptex/*.md` 这类“PDF 旁边的派生 md”不计入 `md/`，由 M3 转换流程生成。

## 终端界面

在仓库内运行 `cargo build --release --locked`，再运行 `bin/paperlit tui`。如果系统安装版尚未更新，请用仓库入口。开发环境提供 ONNX Runtime 和 PDF 转换依赖；语义检索还需已有索引和模型（`PAPERLIT_MODEL_DIR`）。

| 范围 | 按键 | 操作 |
|---|---|---|
| 导航 | `1–4`、`Tab` / `Shift+Tab`、`h/l` | 切换面板；`j/k`、方向键、PgUp/PgDn 移动或滚动 |
| 主屏 | `f` 或 `/`、`s`、`r` | 本地精确、本地语义、远端检索（Tab 换源） |
| 主屏 | `?`、`Esc`、`R`、`q` | 帮助、返回或取消、刷新、退出 |
| 1 文献库 | `Enter`、`n/e/d` | 选库、新建/编辑/删除分组 |
| 2 文献 | `n/e/d` | 新建本地文献、编辑已入库文献、归档本地文献或远端缓存 |
| 2 文献、3 详情 | `Enter`、`c/b/a` | 进入附件、切换星标/写备注/调整分组 |
| 2 文献、3 详情 | `g`、`i/I` | 缓存远端结果、将结果或缓存入库/入库并精选 |
| 2–4 | `p/m` | 打开 PDF / 当前 Markdown |
| 4 附件 | `Enter`、`o`、`v` | 打开或重建缺失项、只打开、用 Vim 编辑（由下方配置提供） |
| 4 附件 | `n/e/d` | 添加用户附件、替换用户附件、解除附件关联（按 `y` 确认） |
| 4 附件 | `P/D` | 重新拉取 PDF / 远端 Markdown；已有时按 `y` 确认 |
| 4 附件 | `M/U` | 从 PDF 生成 Markdown（缺 PDF 先拉取）/ 恢复上一版 |
| 5 设置 | `Enter`、`R`、`Esc` | 编辑或切换、重读配置、返回主屏并保留选择 |

启动时显示“本地文献库”，范围和 `f` 相同。“# 未分组”只显示没有加入任何组的本地文献，不是一个实际分组。按 `a` 加入任一组后自动移出，离开最后一个组后自动回来。

在左栏按 `n` 或选中自定义组按 `e`，填写组名和说明（均必填），`Tab` 切换，`Del` 清空当前项，`Enter` 保存，`Esc` 取消。改名不改变成员。按 `d` 后核对组名和成员数，只有按 `y` 才删除。删除后跳到“# 未分组”：仅属于该组的本地文献会出现在这里，仍属其他组的保留原分组。文献、附件、星标不删除，缓存不会自动入库。

### 新建、编辑和删除文献

在 `2 文献` 按 `n`，输入标题（例如「GPIS详解之（二）」）后按 `Enter`，即可建立一条独立笔记。可以先不准备文件，之后按 `4` → `n` 导入附件。新建不会生成空白 Markdown 文件。

- `Tab` 切换字段；多位作者用分号分隔，年份填四位数字，两项都可留空。在类型一栏按空格切换笔记和论文。`Del` 清空当前项，`Esc` 取消。
- `e` 编辑标题、作者和年份，包括从文件导入或从远端入库的文献。编号和来源不变，旧标题仍可检索。只修改库内记录，不改文件；再次扫描原路径也会保留手改信息。远端缓存要先按 `i` 入库才能编辑。
- `d` 后按 `y` 归档本地文献或远端缓存，其他键取消。归档后从列表、分组视图和检索中隐藏，文件、备注、星标和分组关系保留。当前没有恢复入口，不能靠重新缓存同一来源来恢复。纯远端搜索结果不能编辑或删除。

### 附件与官方字段

独立笔记只显示已有附件。论文的附件面板固定显示三个 paperlit 官方字段和用户附件：

- **PDF pull**：从远端拉取的 PDF（`remote/` 下）。
- **Markdown pull**：从远端拉取的 Markdown 报告（`remote-report`）。
- **Markdown generation**：由 PDF 生成的 Markdown（`text/` 下或 `text_quality=regenerated`）。

官方字段删除后只解除 catalog 关联，磁盘文件保留，并显示为“缺失”占位；选中缺失槽位按 `Enter` 可重建：PDF pull 走拉取 PDF，Markdown pull 用 `fetch-md` 重新获取远端报告，Markdown generation 需要 PDF，若当前没有可用 PDF 会自动先拉取 PDF，再生成并切换。重建保持原文献 ID、来源、分组、星标和备注，不新建文献。

在 `4 附件` 按 `n` 添加或 `e` 替换用户附件，输入本机文件路径后按 Enter。paperlit 将文件复制到 `attachments/<work_id>/` 下的独立子目录，保留文件名，同名文件互不覆盖。之后打开和编辑的是副本，移动或删除原件不影响副本。替换失败时原关联不变。每次只复制所选文件，不会连带复制 Markdown 引用的图片目录。

按 `d` 后按 `y` 只解除关联，替换或解除关联都不会删除旧副本或原件，也不会自动重建用户附件。旧的路径关联、`link --file` 和 `ingest` 仍按原位置读取，不自动搬迁。官方字段不能用 `e` 替换，可直接重新拉取或生成。`4 附件` 面板里的 `n/e/d` 是局部键，优先于自定义命令；文献库和文献面板的 `n/e/d` 分别操作分组和文献。

按 `P` 拉取 PDF 时先尝试普通 HTTP；遇到 Cloudflare 人机验证或登录墙会使用**真实 Chrome**（Patchright 驱动 + 设置页配置的 Chrome 路径）弹出可见窗口等待手动完成，完成后自动继续。使用前会检查 Chrome 路径是否存在且可执行；未设置或无效时拉取失败，并在状态栏提示按 `5` 打开设置页配置。无图形桌面会明确报错。缺少 PDF 时详情显示失败类别（无开放 PDF、需要人机验证、需要登录、未配置 Chrome 路径、网络失败等），可用 `paperlit fetch-pdf <work_id>` 重试。

每篇文献可写一条短备注，例如“复核第 3 页公式”。选中文献按 `b`，用左右键移动光标，`Enter` 保存，`Esc` 取消；`Del` 清空后再按 `Enter` 即可删除。远端结果要先缓存或入库。备注跟随文献编号，换分组、缓存转入本地库、重新生成或恢复正文后都保留。备注不是 Markdown 笔记，不写入附件，不参与检索。

“精选文献”是手动收藏夹，新旧库初始都为空，不从已有文献推断。按 `c` 后出现 ★，再次按 `c` 取消，重启后保留。加星只写入独立标签，不修改来源、入库状态、分组或搜索范围。

远端结果按 `g` 等同于 `promote`（持久缓存），不是命令行临时抓取 `paperlit grab`。远端结果按 `i` 等同于 `promote --curate`。已有缓存（包括旧版按 `i` 保存的文献）在“远端缓存”里按 `i` 即可转入本地，复用原附件、来源、分组和星标，不重新下载。入库后 `f` 立即可查；`s` 语义检索仍取决于向量索引覆盖范围。

远端搜索时按 Esc 会终止本次查询的所有来源，保留原列表，可立即再搜；本地查询按 Esc 丢弃结果。抓取和入库期间仍可浏览当前列表，需等任务结束后再切库或退出。

打开命令可放在 Home Manager 管理的 `config.toml`，个人覆盖写在同目录 `settings.toml`。无需配置时 PDF 和 Markdown 都执行 `open <路径>`。命令须是 PATH 上的可执行文件或明确路径，不读取 shell 别名。Linux 没有 `open` 时可这样配置：

```toml
pdf = ["xdg-open", "{path}"]
md = ["xdg-open", "{path}"]

[[custom]]
key = "v"
label = "编辑选中附件"
args = ["vim", "{path}"]
```

`{path}`、`{id}`（本地 work_id 或远端 source:id）、`{title}` 各占一个参数，原样传入，不经过 shell。用 `xdg-open` 或 `open` 打开附件时，启动器在独立会话中静默运行，不切出界面，退出 paperlit 也不会关闭阅读器。界面只确认启动器启动，不等待阅读器返回。其他打开命令和自定义快捷键仍让出终端，结束后返回界面。修改配置后重启 TUI。要使用管道请自行编写脚本。示例里的 `v` 仅在附件面板生效。`D` 已保留给远端 Markdown 拉取。

### 设置页与分层配置

按 `5` 进入独立全屏设置页（与 1–4 主屏分开）。可编辑项：

| 设置项 | TOML 键 | 默认值 | 说明 |
|---|---|---|---|
| Chrome 路径 | `chrome_path` | 未设置 | 需要真实 Chrome 的 PDF 拉取使用的可执行文件；未设置或无效时拉取失败并提示回到设置页 |
| 浏览器验证超时 | `browser_timeout` | `600` | 等待人工验证的秒数；0 表示不等待，范围 0–86400 |
| 默认远端来源 | `remote_source` | `keyword` | 按 `r` 远端检索的初始来源 |
| 抓取目录 | `grab_dir` | `/tmp/paperlit-grab` | `grab` 的默认输出根目录 |
| 弹出浏览器验证 | `allow_browser` | `true` | 关闭后有验证墙的 PDF 直接失败，不弹真实 Chrome |

设置页同时显示各项来源（内置默认 / Nix 默认 / 用户 / 环境变量）、Chrome 路径是否可用，以及只读的数据目录、数据库、模型目录、浏览器会话缓存和两个配置文件路径。`Enter` 编辑或切换布尔项，`j/k` 选择，`R` 重新读取，`Esc` 或 `1`–`4` 返回主屏。

设置只保存在 TOML 中，不放进 `catalog.db`，方便 Nix 管理：

- 同一目录：`$XDG_CONFIG_HOME/paperlit/`（默认 `~/.config/paperlit/`）。
- 优先级：环境变量 > `settings.toml`（用户可写）> `config.toml`（Home Manager 管理，只读）> 内置默认。按字段覆盖，`[[custom]]` 整组替换。
- 从 v0.6.0 升级：如果 `config.toml` 是个人文件，先备份，将个人覆盖项（如 `chrome_path`）合并到 `settings.toml`，再移走原文件让 Home Manager 接管。不要覆盖已有设置或移动 Home Manager 的符号链接。不再默认读取 `/etc/paperlit/config.toml`。
- 支持环境变量覆盖：`PAPERLIT_CHROME_PATH`、`PAPERLIT_BROWSER_TIMEOUT`、`PAPERLIT_GRAB_DIR`、`PAPERLIT_NO_BROWSER=1`、`PAPERLIT_REMOTE_SOURCE`

TUI 保存时只替换用户文件里对应的顶层值，保留注释、外部命令和 `[[custom]]` 块；用户文件是符号链接时会拒绝覆盖并提示把默认值放到 `config.toml`。设置项里的 `chrome_path` 不自动探测系统 Chrome，需用户明确填写；真实 Chrome 需要 Python 环境含固定版本 **Patchright**（开发和 Nix 打包环境已从固定哈希 wheel 安装，无需手动 `pip`），CNKI 仍使用内置 Chromium。

## 命令

```text
paperlit tui
paperlit init [--json]
paperlit ingest [PATH] [--dry-run] [--no-convert] [--write-md] [--json]

paperlit find <query> [--all] [--limit N] [--json]
paperlit read <query> [--path|--note|--all] [--json]
paperlit get <work_id> [--pdf|--md|--note] [--json]

paperlit remote <query|id> [--source keyword|embedding|openalex|biorxiv|pubmed|cnki|all|逗号列表]
paperlit remote --default <来源或逗号列表>
                        [--limit N] [--json]
paperlit grab <remote-id> [--dest DIR] [--json]
paperlit promote <remote-id> [--curate] [--json]
paperlit curate <work_id> [--json]
paperlit fetch-pdf <work_id> [--force] [--no-browser] [--json]
paperlit fetch-md <work_id> [--json]
paperlit regen-md <work_id> [--json]
paperlit restore-md <work_id> [--json]

paperlit group add <name> --description <text> [--json]
paperlit group list [--json]
paperlit group show <name> [--json]
paperlit group rm <name> [--json]
paperlit group add-work <name> <work_id> [--json]
paperlit group remove-work <name> <work_id> [--json]

paperlit search <query> [--limit N] [--mode auto|semantic|lexical] [--model-dir DIR] [--json]
paperlit reindex [--exact] [--semantic] [--model-dir DIR] [--json]
paperlit model-info [--model-dir DIR] [--json]

paperlit doctor [--json]
paperlit stats [--json]
paperlit link <work_id> --title/--doi/--arxiv/--alias/--file ... [--json]
paperlit version [--json]
```

未实现：`model fetch`（需要网络，M6）。`reindex --semantic` 在模型/索引
缺失时显式失败。

退出码：`0` 成功、`1` 通用、`2` 用法、`3` 未找到、`4` 索引/模型/功能不可用、`5` 远端/网络。

## 热路径：读 Markdown

```sh
bin/paperlit read seyb24 --path
bin/paperlit read "Guo 2019 fractional"              # 直接打印
bin/paperlit read zhao2026ngt --path                 # remote-cache 也可直接读
bin/paperlit read "Heat Kernel Textures" --path      # note-only work 自动读笔记
bin/paperlit read "Guo 2019 fractional" --note       # 显式要笔记；没有则退出 3
```

规则：

- 默认优先全文 `md` / `remote-report`；note-only work 自动回退到笔记。
- `--note` 只读笔记；论文没有笔记时退出码 3。
- 默认 curated-first；`remote-cache` 用 work_id 直接读，按标题查需 `--all`。
- `--path` 输出干净路径，适合 AI 的 `read` 工具；不加则打印内容（header 走 stderr）。
- 需要全部附件路径/元数据时再用 `get`。

## PDF → Markdown

有文字层的 PDF 优先使用 PDFium 读取字形、字号与坐标，按栏整理正文，独立公式输出可编辑 LaTeX，不拿截图代替公式。Pillow 导出部分插图，和 Markdown 放在一起，移动时需保留相邻的 `figures-*` 目录。Node.js 和 KaTeX 可选，用于检查公式能否排版，不保证数学内容正确。PDFium 缺失或失败时尝试仓库内的 MarkItDown。两条路径都离线，输出 `## Page N`。

Linux x86-64 开发环境首次运行 `python3 scripts/setup-pdf.py` 获取校验过的 pypdfium2 5.6.0 和 KaTeX 0.16.22（仅写入忽略的 `target/pdf-deps`；已有目录则不覆盖）。可用 `PAPERLIT_PDF_DEPS` 指向同布局目录；其他平台可使用含 pypdfium2 和 Pillow 的 `PAPERLIT_PYTHON`。完整步骤见 [转换与恢复测试](docs/pdf-native.md)。

### 手动切换版本

`bin/paperlit regen-md <work_id>`：用本地或缓存文献的已有 PDF 生成。当前没有可用 PDF 时会先自动拉取 PDF，再生成并切换；`read --path` 只给当前新版，`get --md` 可查原始附件。转换失败、正文太少、存在多份不同 PDF 时不切换。

`bin/paperlit restore-md <work_id>`：回退一次，连续执行可回到原始状态（可能只有摘要报告或没有 MD）。旧文件不删除；若上版文件缺失，保留当前版本。两条命令都支持 `--json`，返回 `previous`、`current` 和 `can_restore`。

### 重新拉取 PDF

`bin/paperlit fetch-pdf <work_id> [--force] [--no-browser] [--json]`：为已有文献拉取缺失的 PDF 并转换 Markdown，不新建工作或改变来源、状态、分组、星标和备注。默认只处理缺少 PDF 的文献；已有 PDF 必须加 `--force`，TUI 中按 `4` → `P` 后按 `y` 确认，新 PDF 另存，旧 PDF、Markdown 版本和报告保留。下载内容与已有 PDF 相同时不新增版本。

下载先走普通 HTTP；失败且允许图形浏览器时，先检查设置页配置的 `chrome_path` 是否存在且可执行，再调用共享真实 Chrome 适配器（Patchright 驱动）弹出可见窗口，让人工完成 Cloudflare 验证或登录。未设置或无效路径会直接失败（`chrome-unconfigured` / `chrome-missing`）并提示按 `5` 打开设置页；不会静默退回内置 Chromium。真实 Chrome 使用限定来源/域名的独立持久化 profile 放在 `$XDG_CACHE_HOME/paperlit/browser/`，不保存密码；CNKI 继续用内置 Chromium 与限定域 JSON 会话。无图形环境（例如未配置 WSLg 的 WSL）会明确报错，不回退成静默失败的假成功。`--no-browser`、`PAPERLIT_NO_BROWSER=1` 或设置 `allow_browser = false` 只走普通 HTTP。失败原因写入 `meta` 的 `pdf-status:<work_id>`，TUI 详情显示对应类别；成功后清除。

### 重建 Markdown pull

`bin/paperlit fetch-md <work_id> [--json]`：重新从远端拉取该文献的官方 Markdown pull（远端报告），不新建文献，不拉取 PDF，不改动 PDF、Markdown generation 版本、分组、星标和备注。在 `4 附件` 按 `D`，已有报告时按 `y` 确认，内容变化时旧文件保存在同级 `previous-*/` 下；缺失时也可以选中该槽位按 `Enter`。

版本保存在 `$PAPERLIT_DATA/text/versions/revision-*/`。切换使该文献原 MD 的语义索引失效；不自动重建，需要时手动运行 `paperlit reindex --semantic`。来源、分组、星标、PDF、笔记、摘要报告不变。

### 自动转换
- 默认把派生文本写入 `$PAPERLIT_DATA/text/<work_id>/`，不污染语料目录。
- `--write-md` 显式写入 `<root>/md/<stem>.md`，且绝不覆盖已有文件。
- `--no-convert` 只做 catalog；已有派生文本仍会挂到 work。
- 提取失败只记录 problem，不破坏 PDF/已有 md。
- 文字过少的扫描版标记 `low_quality`（v1 不做 OCR）。

真实语料上 9 个缺文本 PDF 全部转换；`lagae11-filtering-solid-gabor.pdf`
仅 28 个非空白字符，被标为 `low_quality`。

## Skill 与 local-first 契约

| 文件 | 作用 |
|---|---|
| `.pi/skills/paperlit/SKILL.md` | `paperlit` skill；本地优先流程、来源标签、禁止自动 promote |
| `AGENTS.md` | 项目级硬规则；任何 agent 都必须遵守 |
| `bin/paperlit` | 稳定开发入口，自动选择 release/debug 二进制 |
| `tests/skill.rs` | skill frontmatter/契约/wrapper 测试 |

安装：

```sh
# OpenResearch（已验证，写入 ~/.local/share/openresearch/user-skills/global/paperlit）
orx skills add ~/paperlit/.pi/skills/paperlit/SKILL.md --no-telemetry

# pi：在 ~/paperlit 下自动发现 .pi/skills/paperlit/
# 全局安装（可选）：
mkdir -p ~/.agents/skills
ln -sfn ~/paperlit/.pi/skills/paperlit ~/.agents/skills/paperlit
```

Skill 的核心规则：

1. 先 `paperlit find`，概念问题再 `paperlit search`。
2. 本地明确没有，才 `paperlit remote`；远端必须 `[REMOTE·<source>]`。
3. 不直接调用 `orx discover` / `orx paper`。
4. 不自动 `promote` / `curate` / `ingest` / `reindex`。
5. `grab` 只写临时目录（默认 `/tmp/paperlit-grab`），不是入库，不得标 `[LOCAL]`。
6. 保留 `source`、`status`、`origin`、`coverage` 与本地路径。
7. 不把 remote-cache 说成本地 `curated` 文献，即使已加星。

开发期入口：

```sh
~/paperlit/bin/paperlit find seyb24
cd ~/paperlit && nix develop --command ~/paperlit/bin/paperlit search "one-point scale independence"
```

## 远端、来源与 promote

- 移植自 [OpenResearch v0.2.27](https://github.com/alphaXiv/OpenResearch/tree/9a2949cfe2b7e9336169fcf6ab0c1ba6d4bc24a3) 的文献客户端（[MIT](LICENSE-OpenResearch)）。元数据由 Rust 直接请求，`grab` / `promote` 保留 curl 下载和本地 PDF 转换，不要求安装或登录 orx。
- `keyword` / `embedding` 查询 alphaXiv；`openalex` 和 `biorxiv` 查询 OpenAlex，后者限制来源为 `S4306402567`；`pubmed` 按相关性查 PMID，再批量解析 XML。用返回的 `source:id` 取详情；alphaXiv 报告 404 时回退到全文，bioRxiv 取最新版。
- 沿用 `OPENALEX_MAILTO`、`OPENALEX_API_KEY`（仅向 OpenAlex 发送 Bearer 头）、`NCBI_EMAIL`。服务地址可用 `ALPHAXIV_API_URL`、`ALPHAXIV_WEB_URL`、`OPENALEX_API_URL`、`BIORXIV_API_URL`、`PUBMED_API_URL` 覆盖。仅将地址指向可信服务。
- `remote` **只读**：不建数据目录、不写 catalog。结果强制带 `[REMOTE·<source>]`。
- 网络/命令失败退出码 `5`；空结果退出码 `3`。
- `promote <remote-id>` 是唯一入库通道：
  - 拉取远端详情，写入 `$PAPERLIT_DATA/remote/<source>/<id>.md`
  - 尝试下载 PDF：arXiv 走 `arxiv.org/pdf`，alphaXiv 独有条目走其 `.pdf` 地址，OpenAlex/DOI 走
    OpenAlex OA 链接，PLOS ONE 走 printable 端点；保存到
    `$PAPERLIT_DATA/remote/<source>/<id>.pdf`。普通 HTTP 被 Cloudflare 人机或登录拦截时，
    共享的真实 Chrome 可见适配器可人工验证后继续（需在设置页配置 Chrome 路径；可用 `PAPERLIT_NO_BROWSER=1` 或设置页关闭）。
  - 如果远端英文文本只有题录 + 摘要，则用已下载 PDF 走上述离线转换流程
    转 Markdown，写入 `$PAPERLIT_DATA/text/<work_id>/`；全文远端文本则保留
    `remote-report`，不重复转换
  - work `status=remote-cache`，`origin=remote:<source>:<id>`（不可改写）
  - 写 `events(action=promote)`；已有旧 promote 再次执行时会补 PDF/派生文本
- PDF 下载失败（闭源、登录墙、Cloudflare 等）不会阻断 promote：保留远端文本并
  在 stderr 给出 warning，TUI 详情从 `pdf-status:<work_id>` 显示失败类别。测试可用
  `PAPERLIT_CURL=<fake-script>` 离线注入；浏览器脚本可在测试中用
  `PAPERLIT_BROWSER_PYTHON` 与 `PAPERLIT_BROWSER_SCRIPT` 替换。
- 下载抗限速：写 `<pdf>.part`，中断后保留并用 `curl -C -` 续传；服务器不支持
  range（curl 33）时自动重下一次；`--max-time` 默认 3600s，并启用
  `--speed-limit 1024 --speed-time 120`（`PAPERLIT_CURL_MAX_TIME` 可覆盖）。
- 标题抽取错误（如 `arXiv preprint`、期刊头、`GitHub:` 链接）用
  `paperlit link <work_id> --title "<正确标题>"` 修正；旧标题自动保留为
  `title-old` 别名，`find` 仍然命中，`group show` 显示新标题。
- `promote --curate` / `curate <work_id>` 显式转 `curated`；`origin` 保留。
- `find`/`search` 默认只查 `curated`；`find --all` 才包含 remote-cache/stub。
- 标签：`[REMOTE·alphaxiv]`、`[LOCAL·promoted]`、`[LOCAL·curated]`、`[LOCAL·note]`。
- `cargo test --locked` 在回环地址模拟四个来源；`python3 tests/tui_smoke.py` 另用独立 tmux 会话和模拟 `open` 检查终端交互，不需要图形环境。

### 并行检索与默认来源

不设置偏好时保持原行为：普通查询只查 alphaXiv 的 `keyword`。在开发仓库用下列命令。涉及知网时先进入 `nix develop .#cnki`。

```sh
bin/paperlit remote 'graph neural networks' --source all --limit 10
bin/paperlit remote 'graph neural networks' --source openalex,pubmed --json
bin/paperlit remote --default openalex,pubmed
bin/paperlit remote 'graph neural networks'
bin/paperlit remote --default keyword
```

- `--source` 只影响本次；`--default` 只保存偏好，不做远程请求。写入用户层 `$XDG_CONFIG_HOME/paperlit/settings.toml`（默认 `~/.config/paperlit/settings.toml`）的顶层 `remote_source`，不重写其他字段和注释；Nix 默认值放同目录 `config.toml`。用户文件为符号链接时请在其管理端设置。旧版 TUI 可能不认识该键，请使用新版。终端界面按 `r` 从偏好起步，Tab 切换。明确的文献编号仍按编号查详情，不会广播。
- `all` 只能单独使用，依次轮取 keyword、openalex、biorxiv、pubmed、cnki 的候选。请求并行发出；bioRxiv 检索实际通过 OpenAlex 的来源过滤。alphaXiv 的语义策略 `embedding` 要单独指定或加入逗号列表。若无需知网可选 `keyword,openalex,biorxiv,pubmed`。
- 命令行和终端界面的远端查询（含单源、组合、`all` 和按编号查详情）按来源独立计时：知网固定 30 秒，其余固定 15 秒。重试、后续请求和人工验证共用这段时间。超时仅停止对应来源，标记 `timeout`，保留其他来源的结果。下载和临时抓取不受搜索时限影响。
- 每源最多请求 `--limit` 条；合并后全局最多保留 `--limit` 条。优先比对来源编号、DOI、无版本号 arXiv 编号，必要时才使用规范化题名、首位作者和年份。优先来源取决于指定顺序而非网速。JSON 数组中的 `matched_sources` 保留各次命中的 strategy、source 和 id；`grab` 仍按一个 `source:id` 抓取，不会自动批量下载。
- 各源的候选数、耗时或错误写到标准错误，不混入 JSON。部分失败且有命中返回 0；全空且无错误返回 3；失败且无可用结果返回 5。详细记录见[来源实测](docs/remote-availability.md)。

### CNKI（中国知网）

NixOS 双端安装包已配置 Python、Playwright 和 Chromium，可直接用 `paperlit remote --source cnki`；通用 PDF 的真实 Chrome 适配器另需 Patchright 与用户配置的 Chrome 路径。自行解压归档时，知网功能需要 Python 的 beautifulsoup4、requests、pdfminer.six、playwright 及匹配的 Chromium。以下是 Linux 开发仓库用法。默认的开发环境和其他来源不要求 Playwright；`#cnki` 额外提供浏览器及 Python 环境。不要把系统安装的旧版 `paperlit` 与仓库里的 `bin/paperlit` 混用。

```sh
nix develop .#cnki
cargo build --locked --release
bin/paperlit remote --source cnki '未成年人审判' --limit 5 --json
bin/paperlit remote 'https://flsy.cbpt.cnki.net/portal/journal/portal/client/paper/13f747e4f842b9f01600e2a6ad2a1252' --json
bin/paperlit grab cnki:flsy.13f747e4f842b9f01600e2a6ad2a1252 --json
```

- 主站按关键词或题名检索首页。使用返回的 `cnki:<id>` 获取详情，不要自行构造编号。平时浏览器在后台运行；出现人机验证，请在 Chromium 窗口中完成验证，成功后自动继续，不需要终端回车。远端查询不会为验证额外延长 30 秒时限。关闭窗口可取消。没有图形桌面时无法交互。普通 HTTP 403 并不等于有验证码，拒绝访问不会自动反复尝试。
- 期刊官网（`*.cbpt.cnki.net`）文章链接也能直接用于 `remote`、`grab` 和显式 `promote`。有公开 PDF 时优先使用。记录已知的官网映射；主站题名、作者列表、期刊均相同且只对应一篇时优先返回官网编号。未知官网链接不会凭期刊名猜测。公开 PDF 不可用时，机构入口只尝试明确的「PDF下载」按钮，不处理购买。请先确认机构允许该用途。
- 主站有稳定编号时沿用库代码、库名和文件名；只有临时链接时用 `kns-…` 本机索引，不把签名链接放进结果或数据库；过期、清理缓存或换机器后需重新检索。会话、临时链接和官网映射单独保存在 `$XDG_CACHE_HOME/paperlit/cnki/`（默认 `~/.cache/paperlit/cnki/`），仅供本人使用，不要同步或提交。只读指不写 catalog，不代表不留浏览器缓存。
- Python 适配器随 Rust 二进制内嵌，并复用 `scripts/browser_guard.py` 的共享浏览器层。非 Nix 环境将 `PAPERLIT_CNKI_PYTHON`（或 `PAPERLIT_BROWSER_PYTHON`）指向装有 BeautifulSoup、requests、pdfminer.six、Playwright 和配套 Chromium 的 Python 解释器。Markdown 转换仍使用原有 helper。
- [数据迁移、验证记录与已知限制](docs/cnki.md)。`grab` 不入库，不需要先迁移。

## grab：抓到临时目录，不入库

```sh
bin/paperlit grab alphaxiv:2610.40113                 # -> /tmp/paperlit-grab/
bin/paperlit grab 10.1145/3306346.3323031 --dest /tmp/x --json
```

- 输入与 `promote` 相同（`source:id` / DOI / arXiv / OpenAlex `W…` / PMID）；检索词先走 `remote`。
- 默认根目录：`$PAPERLIT_GRAB_DIR` > 设置页/用户 `grab_dir` > Nix 默认 `grab_dir` > `/tmp/paperlit-grab`。
- 布局：`<dest>/<source>/<id>/report.md`（题录+摘要）、`paper.pdf`、`paper.md`（PDF 转换或远端全文）。
- 复用 promote 的回退链：摘要-only 时 PDF→Markdown；PDF/转换失败只 warning。
- **不写 catalog**：无 `work_id`、无 `events`、无 FTS 重建，不需要 `init`。
- 已存在的文件直接复用；输出仍标 `[REMOTE·<source>]` 且注明“未入库”。

## 分组：只是组织层

```sh
bin/paperlit group add FGF --description "Fractional Gaussian fields reading"
bin/paperlit group add-work FGF guo2019fgf
bin/paperlit group show FGF --json
bin/paperlit group list
bin/paperlit group rm FGF
```

- 每个组有 `name` + `description`；work 可属于多个组。
- 不改 `status`/`origin`，不影响 `find`/`search`/`read`，不触发 promote/curate。
- `group rm` 只删组和成员关系；`~/papers` 不受影响。
- schema 升级到 v2（新增 `groups` / `work_groups`，旧库自动补建）。

## 语义索引

- 模型：`multilingual-e5-base` fp16 ONNX，768 维，512 tokens。
- 推理：Rust `ort`（load-dynamic，ORT 1.23）+ `tokenizers`。
- 前缀：passage 用 `passage: `，query 用 `query: `；masked mean pooling + L2。
- chunk：400 tokens，重叠 64，最大 500；保留 `page`、`char_start/end`。
- 只索引 `curated` 且 `text_status=available` 的文件；`low_quality` 和远端不索引。
- 向量存 `chunks` 表 BLOB（float32），v1 暴力余弦；同 work 多 chunk 取最高分。
- 索引记录 model_id / model_sha256 / dim / chunk_config / schema_version。
- `search` 对多词/自然语言 query 走向量；ASCII 单 token 默认走 FTS/精确匹配（中文短语仍走语义；`--mode semantic` 可强制向量）。
- `search` 返回 `coverage`；`stats` 显示覆盖率和 chunk 数。

## 当前语料结果

```sh
export PAPERLIT_DATA=$(mktemp -d)
paperlit init
paperlit ingest ~/papers          # 9 次 PDF 转换，约 26s
paperlit reindex --semantic       # 1800 chunks；base 模型在 CPU 上更慢
```

- 25 PDF、17 md
- 26 works = 24 paper + 2 note
- 51 files = 25 pdf + 26 md（17 原始 md + 9 派生 md）
- 1 组重复哈希：`pdf/donsplat.pdf` 与 `pdf/gptex/donsplat.pdf`
- `missing_text=0`；`low_quality=2`（同一篇的 pdf + md）
- `coverage = 25/26 = 96.2%`（低的那个是 `lagae2011fsg`）
- `doctor`：duplicate_hash=1、alias_conflict=2（`zhou26` 被两篇共享）、errors=0
- `model-info`：model/tokenizer SHA-256 与 manifest 一致
- 真实 promote 示例：`alphaxiv:2610.40113` → `zhao2026ngt`，
  `remote-cache` → `curated`，`origin=remote:alphaxiv:2610.40113` 始终不变

验收查询：

```sh
paperlit find seyb24
paperlit find "Guo 2019 fractional"
paperlit find 10.1145/3306346.3323031
paperlit find does-not-exist          # exit 3

paperlit search "one-point scale independence"      # Davis 2004 top-1
paperlit search "fractional"                         # 单 token：自动走 FTS
paperlit search "one-point" --mode semantic            # 强制向量
paperlit search "fractional Gaussian fields spatially correlated media"  # Guo top-1
paperlit search "相关介质的分数高斯场"                # Guo 在默认 limit 20 内（rank 13）

# 远端（原生客户端）
paperlit remote "fractional Gaussian fields" --limit 2
paperlit promote alphaxiv:2610.40113
paperlit find "Non-Gaussian transport" --all          # [REMOTE·alphaxiv]
paperlit curate zhao2026ngt
paperlit find "Non-Gaussian transport"                # [LOCAL·promoted]
```

语义分数只用于候选排序，不是置信度；中文翻译/英文原文同时存在时仍有语言偏置。
单词/精确术语请用 `find`/`read`/`rg` 或默认的 lexical 模式。

## M3 边界

- `model fetch` 需要网络，留到 M6；当前使用共享目录或 `PAPERLIT_MODEL_DIR`。
- 语义索引存在 `catalog.db` 的 `chunks` 表（REQUIREMENTS 第 9 节），
  没有单独的 `index.db`。
- `low_quality` 文本不进入语义索引。
- 本仓库 flake 提供开发环境；NixOS 安装在宿主 flake 中维护。`model fetch` 尚未实现。
- 远端报告写入 `remote-report` role；`curate` 后由 `reindex --semantic`
  纳入语义索引（`reindex` 需显式运行）。
