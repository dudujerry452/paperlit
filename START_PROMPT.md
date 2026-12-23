# paperlit — 新对话启动提示词

你在继续一个已经完成需求与 spike 的项目：**paperlit**。

工作目录：`~/paperlit`

先读这两份文档，再动手：

1. `~/paperlit/REQUIREMENTS.md` — v0.6，唯一需求来源。
2. `~/paperlit/spike/SPIKE.md` — M2 已完成证据；**不要重做 spike**。

## 项目目标

一个本地优先的文献资产管理器，核心是四项：

1. **精确查询**：标题/作者/别名/DOI/arXiv/文件名，本地、确定性。
2. **语义查询**：按意思搜本地全文与笔记，中文 query 能命中英文文献。
3. **远端检索**：由 `paperlit` 原生请求四个来源，标记 `[REMOTE]`，无需 `orx`。
4. **资产与来源管理**：`work_id` 统一 PDF/文本/笔记；区分 `curated` 与 `remote-cache`；显式 `promote`。

最终还要提供一个 `paperlit` skill，强制 agent 本地优先。

## 已锁定的决定（不要重新讨论）

- Rust 主程序发布时构建一次；Nix 下载固定版本和哈希的 GitHub Release，模型另行校验。
- 文档转换：使用已 vendor 的 MarkItDown v0.1.4（`vendor/markitdown`）；PDF 已 patch 出 `## Page N`；**不要用 pymupdf4llm**。
- 语义模型：预构建 **ONNX fp16**（`Xenova/multilingual-e5-base`），ONNX Runtime 推理。
- **不要使用 llama.cpp、GGUF、torch/transformers，也不要做构建期模型转换。**
- 模型目录包含 `model.onnx`、`tokenizer.json`、`model.json`、`LICENSE`；hash 见 `REQUIREMENTS.md` 第 8.2 节。
- 数据目录：`$XDG_DATA_HOME/paperlit`；语料默认在数据目录的 `library/` 下，`PAPERLIT_ROOT` 可覆盖。保留 `~/papers` 原件。
- 本地语义索引只含 `curated`；远端结果不进入本地索引。
- 不自动 promote；promote 必须显式。

## 当前进度

- M0 需求：完成（v0.6）。
- M2 模型/文档转换 spike：完成（见 `spike/SPIKE.md`）。
- M1 骨架 + catalog + 精确查询：**完成**。
- M3 PDF→Markdown + chunk + ONNX 语义查询：**完成**。
  - `nix develop` 开发环境与 `flake.nix`、`flake.lock` 已就绪。
  - 模型目录：`~/shared/paperlit/models/multilingual-e5-small/2026-11-21/`。
  - 真实语料：25 PDF / 17 md → 26 works、51 files、1800 chunks、coverage 25/26。
- M4 远端/来源/promote/curate：**完成**。
  - `remote` 只读、`[REMOTE]` 标签；`promote`/`curate` 写 events，origin 不变。
  - 已移植 OpenResearch v0.2.27，离线 HTTP 测试覆盖四个来源及失败/空结果。
- M5 skill + orx/pi 集成：**完成**。
  - `.pi/skills/paperlit/SKILL.md`、`AGENTS.md`、`bin/paperlit`。
  - 已通过 `orx skills add` 注册；pi 可在 `~/paperlit` 下自动发现。
- `bin/paperlit tui`：终端界面与 CLI 共用 Rust 后端。配置和快捷键见 `README.md`。`python3 tests/tui_smoke.py` 用隔离的 tmux、HTTP 和 open 替身验证交互。
- M6 flake package / model 分发：部分（devShell 已有）。

## 你现在要做的是 M6

只做以下内容：

- 项目 flake 提供开发环境，宿主 flake 提供 `packages.x86_64-linux.paperlit`。
- 用 `scripts/release-linux.sh` 打包，宿主 Nix 使用固定哈希的 Release。
- 构建期 `fetchurl` 下载 ONNX fp16 与 tokenizer，校验 SHA-256，安装到
  `$out/share/paperlit/models/multilingual-e5-base/<version>/`。
- wrapper 注入 `PAPERLIT_MODEL_DIR`、`PAPERLIT_PDF2MD`、`ORT_DYLIB_PATH`；
  不硬编码用户 home。
- 文档转换：vendored MarkItDown + pdfminer.six 由 Nix 打包，不联网、不 pip。
- `checks.<system>.paperlit` 运行离线测试（至少 exact；语义测试可依赖模型）。
- `nix build .#paperlit` 可复现；`ldd` 无意外动态依赖。
- 记录 closure 体积与构建时间。

**不要**在 M6 改远端/语义架构。

## M6 验收

- 在宿主 flake 运行 `nix build .#paperlit` 成功，使用预编译 paperlit。
- 构建期下载并校验 ONNX/tokenizer SHA-256。
- 运行时 `model-info` 指向 store；`PAPERLIT_MODEL_DIR` 可覆盖。
- 断网运行 `find/search` 正常。
- wrapper 不硬编码用户 home；文档转换 helper 由 Nix 提供。
- `checks` 可运行；测试通过，变更摘要清晰。

## 工作方式

- 先读文档和现有目录，复述计划，再动手。
- 不修改 `~/papers`；不删除 `spike/` 证据。
- 每步可验证；给出变更摘要和测试命令。
- 遇到与需求书冲突的地方，先问，不自行改架构。
- 用中文交流，回答尽量简洁。

## PDF 原生转换分支补充

- 当前 PDF 优先用 `scripts/pdf_native/`，MarkItDown 作为后备。不要把独立 pdf-test 的运行目录当成部署依赖。
- `regen-md` 和 `restore-md` 是显式写操作。验证时使用隔离目录，参见 `docs/pdf-native.md`。

## TUI 分组管理

- `2 文献` 的 `n/e/d` 见 `src/tui/works.rs`。新建无需文件，只有已入库文献可编辑；本地和缓存均可按 `d` 后 `y` 归档，远端结果不允许。归档保留关联；过滤分组列表和计数、语义覆盖率时要排除归档记录。重新扫描须保留空文献编号、跳过已归档路径，并尊重 `manual-metadata:<work_id>` 标记的标题、作者和年份。隔离测试：`cargo test --locked --offline tui::works`，终端测试还覆盖从缓存到入库的权限变化。
- 仅左栏使用 `n/e/d` 新建、编辑、删除分组。改名保留 group_id，刷新时按编号重新定位，不能沿用排序前的下标。
- 删除只解除本组关系。“# 未分组”是动态视图，不是需要创建或写入的组。
- 在仓库根目录验证（需要 tmux，使用临时文献库）：
  - `cargo build --release --locked --offline` → 输出 `Finished ... release ...`，更新 `bin/paperlit` 优先调用的程序。
  - `python3 tests/tui_smoke.py` → 输出终端画面，退出码 0；覆盖改名、旧名复用、取消删除、多组、最后一组和远端缓存。

## PDF 重新拉取与人工验证

- 共享浏览器层在 `scripts/browser_guard.py`，通用 PDF 适配器在 `scripts/pdf_fetch.py`；来源适配器只决定候选 URL 与允许范围，验证逻辑不散落到各来源。
- `fetch-pdf` 与终端 `4` → `P` 写 catalog：默认不覆盖已有 PDF，`--force`/确认后另存，保留旧 PDF、报告与 MD 版本；相同字节不新增版本。
- Cloudflare/登录验证使用设置页配置的真实 Chrome（Patchright 驱动），人工完成后继续；未配置/无效 Chrome 路径时失败并提示按 `5` 设置；无图形环境必须明确报错。真实 Chrome 使用限定来源/域名的独立 profile，不存密码；CNKI 继续使用内置 Chromium。Patchright 1.64.4 以固定 URL+SHA-256 的 wheel 装进 flake devShell、`#cnki` 和 NixOS paperlit Python 环境；不修改 flake.lock，不加入系统 Chrome。设置与数据库分开，Home Manager 管理只读 `$XDG_CONFIG_HOME/paperlit/config.toml`，用户在同目录 `settings.toml` 覆盖，设置页及 `remote --default` 只写后者。测试不能访问真实库或真实出版社。

## 文献短备注

- `2/3` 管理文献（`c/b/a`、远端 `g/i/I`、缓存 `i/I`），`2–4` 用 `p/m` 打开。`4` 用 `P/D` 拉 PDF/远端 Markdown（已有需 `y`），`M/U` 生成/恢复，`o` 只打开，`v` 是 Home Manager 配置的 Vim 命令。
- TUI 的 `b` 编辑 `meta` 中的 `remark:<work_id>`，不能写到 Markdown 笔记或搜索片段（`Row.note`）。多终端同时编辑时，不覆盖另一个终端已保存的修改。
- 上面的终端测试也检查中文编辑、取消与删除、缓存转入本地、正文版本切换及并发修改。

## 附件与官方字段

- 官方字段附件只有三个：PDF pull（远端 PDF）、Markdown pull（远端 Markdown 报告）、Markdown generation（PDF 生成的 MD）。删除只删 catalog 关联，磁盘文件和其他元数据保留；可在 `4 附件` 面板选缺失槽按 `Enter` 重建，或使用 `fetch-pdf`/`fetch-md`/`regen-md`。
- Markdown generation 需要 PDF；若当前没有可用 PDF，`regen-md`/`M` 先自动拉取 PDF 再生成，失败不得伪造 MD。
- 其他附件是用户导入附件：`4 附件` 面板局部 `n` 添加本机路径、`e` 替换、`d` 后 `y` 删除、`Enter` 打开；添加和替换均复制到 `$PAPERLIT_DATA/attachments/<work_id>/import-*/` 再登记副本，失败回滚。保留原件与旧副本，删除只解除关联，不自动重建。`link --file` 和 `ingest` 不迁移。官方附件不可用 `e` 替换，可直接拉取或生成。附件面板局部键优先于自定义命令；分组 `n/e/d` 仍仅在左栏生效。
