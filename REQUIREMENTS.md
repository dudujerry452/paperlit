# paperlit — 需求书

- **状态**：draft v0.6（M2 spike 完成；模型路线已定）
- **日期**：2026-11-21
- **工作目录**：`~/paperlit`
- **目标产物**：Rust 主程序 `paperlit` + vendored MarkItDown 文档转换 + 预构建 ONNX fp16 语义模型；Nix 安装校验过的 GitHub Release，单独下载并校验模型。
- **本文档范围**：需求与已确定的技术决定。实现从 M1 开始。

> Spike 证据与复现命令见 `spike/SPIKE.md`。

---

## 1. 背景

当前本地文献状态：

- `~/papers` 有 25 个 PDF、17 个 md；部分 PDF 没有对应文本，部分 md 与 PDF 文件名对不上。
- `orx` 的核心是实验管理；`orx discover` 是远端检索；`orx-paper-library` 只是把远端报告缓存成一个扁平 `index.md`。
- Khoj 需要 Docker + PostgreSQL/pgvector + 模型，且当前 embedding 模型加载失败。
- 精确查询没有权威目录：文件名、别名、DOI 之间没有稳定映射。
- 语义查询没有可控、离线、来源清晰的本地索引。
- 需要明确区分“本地可检索文献”和“远端检索结果”。

## 2. 范围

### 2.1 对外能力

1. **精确搜索**：标题/作者/别名/DOI/arXiv/文件名，本地、确定性。
2. **语义查询**：按意思搜索本地全文/笔记，支持中文 query 命中英文文献。
3. **远端搜索**：Rust 原生请求 alphaXiv、OpenAlex、bioRxiv、PubMed，沿用 OpenResearch 的配置与 `source:id`。
4. **临时抓取**：`grab` 复用 promote 的抓取/转换回退链，把远端 PDF + Markdown 落到一个普通目录（默认 `/tmp/paperlit-grab`），不写 catalog。
5. **论文分组**：组名 + description；把 work 加入/移出组，只是组织层。
6. **终端界面**：`paperlit tui` 共享 CLI 业务逻辑，面板浏览、后台检索、显式缓存与入库、配置外部命令。
7. **agent skill**：把“本地优先、远端标注、禁止自动 promote”写成契约。

### 2.2 支撑能力

- 资产目录：`work_id`、files、authors、aliases、chunks、events。
- ingest：PDF/md/笔记/图表入库、哈希、去重、元数据。
- 文档转换：vendored MarkItDown（PDF/Office/HTML 等）→ Markdown。
- 语义模型：预构建 ONNX fp16 `multilingual-e5-base`，ONNX Runtime 推理。
- 来源与状态：`curated` / `remote-cache` / `origin` / `promote`。
- 维护：`doctor`、`stats`、`reindex`。
- Nix：按版本和哈希安装预编译 Release；构建期下载并校验模型。

### 2.3 非目标

- 不依赖 orx 可执行文件，不移植其账户、遥测或实验管理。
- 不是 PDF 阅读器/编辑器、Zotero 替代品、聊天应用。
- 不做云同步、多用户、权限系统。
- 不自动把远端结果入库；promote 必须显式。
- `grab` 只写临时目录，不写 catalog、不改 `status`/`origin`；它不是 promote。
- 分组不参与检索排序/过滤，不做层级组、自动分组或 tag 合并。
- v1 不做 Web UI；CLI 优先。
- **v1 不做 OCR**；扫描版 PDF 标 `low_quality`。
- v1 不要求 ANN/向量数据库；小规模暴力检索即可。
- 不把模型编译进二进制。
- **Nix 部署不在目标主机编译 Rust**；使用固定版本和 SHA-256 的 Release。
- **不使用第三方 GGUF**；不使用 llama.cpp；不做构建期模型转换。
- **模型使用预构建 ONNX fp16**，构建期下载并校验 SHA-256。

## 3. 目标

- **G1 精确查询**：本地确定性查找，带 `match_reason`。
- **G2 本地语义查询**：跨语言（中→英）语义检索，离线可用。
- **G3 资产级管理**：每篇论文一个稳定 `work_id`；PDF、文本、笔记、图表、远端报告都是附件。
- **G4 来源可见**：本地索引只含 curated；远端结果单独返回并强制 `[REMOTE]`。
- **G5 Nix 构建简单可复现**：从 Release 安装 Rust 程序；构建期下载 ONNX 模型与 tokenizer 并校验；无 torch/transformers。
- **G6 共享目录可覆盖**：`PAPERLIT_MODEL_DIR`/`--model-dir` 可指向共享模型目录。
- **G7 agent 契约**：通过 skill 把 local-first 与 provenance 变成硬规则。

## 4. 术语

| 术语 | 含义 |
|---|---|
| **work** | 一篇论文的权威身份，拥有稳定 `work_id` |
| **file** | work 的附件：PDF、派生文本、笔记、图表、远端报告 |
| **asset** | 一个 work 及其全部 files/metadata/状态 |
| **chunk** | 语义检索的文本片段，带 work/file/页/偏移 |
| **curated** | 进入默认本地检索的资产，与精选标记无关 |
| **精选文献** | 用户手动加星的库内文献，可包括远端缓存，初始为空 |
| **remote-cache** | 从远端抓取但尚未 curated 的资产 |
| **origin** | 资产最初来源：`local` 或 `remote:<source>:<id>`，不可改写 |
| **model dir** | `model.onnx`、`tokenizer.json`、manifest、license 所在目录 |
| **coverage** | 语义索引覆盖的 work 数 / 总 work 数 |

## 5. 用户与场景

**用户**：本地有论文 PDF、markdown 笔记、研究记录的研究者；通过终端和 coding agent 使用。

1. “找 Seyb 2024 那篇。” → 精确查询。
2. “哪篇讲了 one-point scale independence？” → 语义查询。
3. “用中文问 fractional Gaussian fields。” → 跨语言语义查询。
4. “这个结果来自本地检索还是远端检索？” → 来源标记。
5. “把这篇远端论文收进本地库。” → 显式 promote。
6. “这篇 PDF 有没有全文？” → `doctor`/`stats` 显示 `text_status`。
7. “agent 回答文献问题前，先查本地。” → skill 强制 local-first。

## 6. 功能需求

### FR-CAT：资产目录

- **FR-CAT-1** 从目录 ingest PDF、md、笔记、图表；生成 works/files/authors/aliases。
- **FR-CAT-2** 计算 SHA-256；重复文件不重复入库；报告重复。
- **FR-CAT-3** 元数据来源：文件名约定、markdown 头部、PDF metadata、DOI/arXiv 正则；缺失时允许手工 `link`。
- **FR-CAT-4** `work_id` 稳定、可读、创建后不可变。
- **FR-CAT-5** ingest 默认不改动、不移动、不删除原文件；`--dry-run` 无副作用。
- **FR-CAT-6** 支持多版本/补充材料挂同一个 work。
- **FR-CAT-7** 支持 `aliases`：简称、中文名、旧文件名、标题变体。
- **FR-CAT-8** `link <work_id> --title <text>` 可显式修正抽取错误的标题；旧标题保留为 `title-old` 别名，FTS 重建。

### FR-EXACT：精确查询

- **FR-EXACT-1** 按 DOI/arXiv 精确匹配。
- **FR-EXACT-2** 按别名/文件名精确匹配。
- **FR-EXACT-3** 按标题/作者多词 AND 匹配（FTS5 或等价）。
- **FR-EXACT-4** 模糊兜底（trigram/编辑距离），返回 `match_reason`。
- **FR-EXACT-5** 默认只查 `curated`；`--all` 才包含 `remote-cache`/`stub`。
- **FR-EXACT-6** `get <work_id>` 返回 pdf/md/note 的本地路径。

### FR-SEM：语义查询

- **FR-SEM-1** 对 curated 且 `text_status=available` 的文本切 chunk、生成向量、建本地索引。
- **FR-SEM-2** 查询时只嵌入 query；余弦相似度 top-k；不调用网络。
- **FR-SEM-3** 结果映射回 `work_id`/`file_id`/页码/字符偏移，并返回 snippet。
- **FR-SEM-4** 支持中文 query 命中英文文档（跨语言）。
- **FR-SEM-5** 返回 coverage 头。
- **FR-SEM-6** 索引不可用时明确报错或退回 lexical。
- **FR-SEM-7** 同一 work 的多 chunk 结果去重/聚合。
- **FR-SEM-8** 使用 `multilingual-e5-base`：`passage: `/`query: ` 前缀，mean pooling，L2 normalize，768 维，最大 512 tokens。ASCII 单 token query 默认走 FTS；中文短语仍走语义。
- **FR-SEM-9** 推理使用 **ONNX Runtime**；模型为预构建 ONNX fp16；不使用 llama.cpp，不使用 GGUF。
- **FR-SEM-10** 模型输出必须与 ONNX fp32 参考一致；spike 已达标（cosine = 1.0，排名完全相同）。
- **FR-SEM-11** Rust 侧优先用 `ort` crate + `tokenizers` crate；若 Nix 链接问题无法解决，退回受控 Python helper。

### FR-PDF：文档转换（原生 PDFium，MarkItDown 后备）

- **FR-PDF-1** PDF 优先读取原生字形、基线和横线，重建阅读顺序、标题与可编辑 LaTeX；插图单独保存。保留 vendored MarkItDown v0.1.4 作为后备。
- **FR-PDF-2** PDF converter 已本地 patch：逐页提取，输出 `## Page N` 标记。
- **FR-PDF-3** 输出 Markdown 到数据目录；`--write-md` 可显式写入语料目录。
- **FR-PDF-4** 记录 `text_status`：`available | missing | low_quality`。
- **FR-PDF-5** chunk 继承页码锚点，支持“这句话来自第几页”。
- **FR-PDF-6** 扫描版标记 `low_quality`；v1 不做 OCR。
- **FR-PDF-7** 提取失败不得破坏原 PDF 或已有 md。
- **FR-PDF-8** 原生路径使用 pypdfium2，Pillow 提取插图，可选 Node.js + KaTeX 检查语法；后备依赖 `pdfminer.six` 等。转换时不联网。
- **FR-PDF-9** 不引入 `pymupdf4llm` 作为运行时依赖。
- **FR-PDF-10** `regen-md <work_id>` / TUI `M` 复用本地或缓存的 PDF，生成独立版本，正文有效才切换。若当前没有可用 PDF，先自动调用 `fetch-pdf` 流程拉取 PDF，再生成并切换；拉取或转换失败不凭空生成。旧 MD 与报告、笔记和 PDF 原件保留；不改变文献 ID、来源、分组、星标与状态。
- **FR-PDF-11** `restore-md <work_id>` / TUI `U` 逐次恢复到上个版本，直至原始附件状态。两条命令支持 JSON；操作失败不改变当前选择，切换后不得检索到旧 MD 的语义片段，不自动执行索引重建。
- **FR-PDF-12** `fetch-pdf <work_id> [--force] [--no-browser] [--json]` / TUI `P` 为已有本地文献或远端缓存重新拉取 PDF 并转换 Markdown，不新建 work，不改变来源、状态、分组、星标、短备注；默认拒绝已有 PDF，`--force`/`y` 确认后另存并保留旧 PDF、报告和 Markdown 版本，字节相同时不新增版本。下载先走普通 HTTP，失败且允许图形浏览器时使用共享真实 Chrome 适配器（Patchright 驱动 + 用户配置的 Chrome 可执行文件）弹出可见窗口，让用户手工完成 Cloudflare 验证或登录；真实 Chrome 路径缺失或不可执行时拉取直接失败（`chrome-unconfigured` / `chrome-missing`），提示按 `5` 打开设置页检查时 `chrome_path`，不得静默改用内置 Chromium。浏览器逻辑集中在共享适配器，来源适配器只提供候选 URL 和范围校验；不保存密码，真实 Chrome 使用限定来源/域名的独立持久化 profile（0700）放在用户浏览器缓存下，CNKI 仍使用内置 Chromium 与限定域 JSON 会话。验证按 `browser_timeout` 超时，拒绝循环时明确报错；WSL/无图形环境明确报错。失败类别持久化到 `meta` 的 `pdf-status:<work_id>`，TUI 详情显示，成功后清除。

### FR-NOTE：笔记

- **FR-NOTE-1** `notes/<work_id>.md` 作为论文笔记；frontmatter 可带 `work_id`、`tags`。
- **FR-NOTE-2** `notes/inbox/` 放未整理笔记；没有 `work_id` 也可被语义索引。
- **FR-NOTE-3** 笔记是 work 的 0..N 附件，不强制每篇论文都有笔记。
- **FR-NOTE-4** 笔记与全文使用同一套 chunk/索引机制。

### FR-ATTACH：附件与官方字段

- **FR-ATTACH-1** 附件分两类：paperlit 官方字段附件与用户导入附件。官方字段有三个：**PDF pull**（远端拉取的 PDF，位于数据目录 `remote/`）、**Markdown pull**（远端拉取的 Markdown 报告，`role=remote-report`）、**Markdown generation**（由 PDF 生成或重新生成的 Markdown，`role=md` 且 `text_quality=regenerated` 或位于数据目录 `text/` 下）。面板导入的副本在 `attachments/` 下，按扩展名登记为 `pdf`/`md`/`figure`/`note`；已有外部路径关联保留用户附件分类。
- **FR-ATTACH-2** 三个官方字段可删除后重建：PDF pull 用 `fetch-pdf`/TUI `P` 或附件面板缺失占位 Enter；Markdown pull 用 `fetch-md <work_id>`/附件面板 `D` 或缺失占位 Enter；已有报告时 `D` 后需按 `y`，内容变化保留旧文件；Markdown generation 用 `regen-md`/TUI `M` 或附件面板缺失占位 Enter。删除附件只解除 catalog 关联，不删除磁盘文件、其他附件、分组、星标、短备注或文献 ID；重建复用原 work，不新建文献。
- **FR-ATTACH-3** Markdown generation 启动时必须已有可用 PDF；若 `pdf` 缺失则先自动执行 PDF 拉取流程，再转换并切换。拉取失败或转换后正文不足时不生成假 Markdown。
- **FR-ATTACH-4** 用户导入附件可添加、替换、删除；面板添加/替换将所选文件独立复制到 `$PAPERLIT_DATA/attachments/<work_id>/import-<随机标识>/`，保留原文件名，同名不覆盖；以副本计算哈希、大小并登记其路径，读写均针对副本。复制或登记失败时不改变旧关联、不留半成品。替换保留旧文件；删除只解除关联，不删除原件或副本，也不自动重建。不改变 `link --file` 和 `ingest` 的路径语义。官方字段附件不能手动替换路径，须用对应拉取或生成流程更新。
- **FR-ATTACH-5** 论文的附件面板显示三个官方槽位（缺失时显示缺失占位）和用户附件，独立笔记只显示已有附件；局部快捷键 `n` 添加用户附件、`e` 替换选中用户附件、`d` 后按 `y` 确认删除选中附件、`Enter` 打开已有附件或重建选中的缺失官方槽位。附件面板的局部键优先于自定义命令；离开附件面板后其他面板的 `n/e/d` 与自定义命令保持原语义。

### FR-PROV：来源与资产状态

- **FR-PROV-1** 状态机：`stub → curated`；`stub → remote-cache → curated`；`curated/remote-cache → archived`。
- **FR-PROV-2** `origin` 不可改写；promote 后仍保留 `remote:<source>:<id>`。
- **FR-PROV-3** 本地语义索引只包含 `curated` 且文本可用的资产；远端结果不进本地索引。
- **FR-PROV-4** 所有查询结果必须带 `source` 与 `status`。
- **FR-PROV-5** 输出格式：
  - `[LOCAL·curated]`
  - `[LOCAL·promoted]`
  - `[LOCAL·note]`
  - `[REMOTE·<source>]`
- **FR-PROV-6** `promote`/`curate` 写 `events` 审计。
- **FR-PROV-7** 禁止自动 promote。

### FR-GROUP：论文分组

- **FR-GROUP-1** 组由 `name`（唯一、大小写/宽度不敏感）+ `description` 组成；两者均非空。
- **FR-GROUP-2** work ↔ group 为多对多；一个 work 可属于多个组。
- **FR-GROUP-3** `group add/list/show/rm`、`group add-work/remove-work`；均支持 `--json`。
- **FR-GROUP-4** 分组是纯组织层：不改 `status`/`origin`，不影响 `find`/`search`/`read` 的排序或过滤，不触发 promote/curate/ingest。
- **FR-GROUP-5** `group rm` 只删组与成员关系，不删 work；不触碰 `~/papers`。
- **FR-GROUP-6** 组信息随 `Work` JSON 输出（`groups: [name...]`）；写 `events` 审计。
- **FR-GROUP-7** TUI 编辑组名、说明时保留 group_id 和全部成员；改名前的名称可再次使用。删除只移除本组及其成员关系，保留其他组、星标、附件和文献。

### FR-GRAB：临时抓取

- **FR-GRAB-1** `grab <remote-id> [--dest <dir>] [--json]`；输入与 `promote` 相同（`source:id`/DOI/arXiv/OpenAlex `W…`/PMID），不接受自然语言检索词。
- **FR-GRAB-2** 复用 promote 的抓取链与回退：原生获取题录或全文 → PDF URL 解析/下载 → 远端文本仅摘要时 PDF→Markdown；失败只 warning 不阻断。
- **FR-GRAB-3** 输出目录默认按环境变量 `PAPERLIT_GRAB_DIR` > 用户设置 `grab_dir` > Nix 默认 `grab_dir` > `/tmp/paperlit-grab` 解析，布局 `<source>/<id>/`，包含 `report.md`、`paper.pdf`（若有）、`paper.md`（若有）。
- **FR-GRAB-4** 不写 catalog：不建 `work_id`、不写 `works/files/events`、不重建 FTS/语义索引；不需要 `init`。
- **FR-GRAB-5** 输出保留 `source`/`id`/`origin` 与 `[REMOTE·<source>]` 语义，并标明“未入库”。
- **FR-GRAB-6** 已存在的 `paper.pdf`/`paper.md`/`report.md` 直接复用，不重复下载/转换。

### FR-REMOTE：原生远端检索

- **FR-REMOTE-1** 按策略请求搜索接口，或按 `source:id`、DOI、arXiv、OpenAlex W 编号、PMID 请求详情。
- **FR-REMOTE-2** 远端结果默认只读，不写 catalog；`promote` 时才落盘到 `remote/`。
- **FR-REMOTE-3** 原生解析 JSON、Markdown 和 PubMed XML；`grab`、`promote` 优先用 `curl` 下载 PDF，失败时在允许图形浏览器（设置 `allow_browser = false` 或 `PAPERLIT_NO_BROWSER=1` 可关闭）且配置了有效真实 Chrome 路径的条件下使用共享可见适配器人工验证后下载；未配置路径时失败并提示设置页。本地 `find/search/get` 必须离线可用。
  - 下载写 `<pdf>.part`，失败保留并用 `curl -C -` 续传；服务器不支持 range（curl 33）时重试一次从头下载。
  - `--max-time` 默认 3600s，另用 `--speed-limit 1024 --speed-time 120` 中止真正停顿的传输；`PAPERLIT_CURL_MAX_TIME` 可覆盖。
- **FR-REMOTE-4** 远端结果必须保留 `source`、`id`、标题、时间等元数据。
- **FR-REMOTE-5** 网络失败要区分“无结果”和“请求失败”。
- **FR-REMOTE-6** 保留 `OPENALEX_MAILTO`、`OPENALEX_API_KEY`、`NCBI_EMAIL`、各来源服务地址覆盖；密钥不进入命令行和结果。
- **FR-REMOTE-7** 标题抽取只在 header 区域找标题：跳过 `arXiv preprint`、期刊头、`GitHub:`/URL 行，拼接换行的标题，且不采用正文里的 `# ` 图注。

- **FR-REMOTE-8** CNKI 适配器支持关键词、题名、来源编号及期刊官网 URL。优先公开 PDF，机构网页只使用授权入口。出现验证码时切到可见浏览器，阻塞等待用户手动完成，成功后继续；不得自动解题或付款。会话状态与临时链接仅保留在独立的用户缓存。
- **FR-PROV-8** v3 目录保留不可变 `origin` 和原有 `status`；`source` 表示提供方（本地为 `local`），`source_id` 为其编号，`source_url` 为可公开的详情地址。保存期刊、摘要、关键词、卷、期与文献页码。旧库可离线只读；迁移从 origin 回填提供方与编号，不猜 URL。

- **FR-REMOTE-9** 未设置偏好时保留 keyword。remote --default 持久设置检索来源；--source 只覆盖本次。all 显式并行查询五个来源；也可用逗号组合策略。结果稳定轮取、去重、保留各命中的来源编号，limit 是总上限。一个来源失败不抹掉其他命中；不得把部分失败导致的空结果报告为确定无结果。已识别的编号只走详情查询。
- **FR-REMOTE-10** 远端检索含编号详情，单源和多源均按每次来源任务计时：知网 30 秒，其他 15 秒，包含重试和人工验证。超时终止该来源，标明超时并按来源失败处理。不改变抓取、入库的下载时限。

### FR-MODEL：模型分发与管理

- **FR-MODEL-1** 模型不内嵌；以独立目录分发，包含：
  - `model.onnx`
  - `tokenizer.json`
  - `model.json`（manifest）
  - `LICENSE`
- **FR-MODEL-2** 模型固定为 `multilingual-e5-base` 的预构建 ONNX fp16，768 维，最大 512 tokens。
- **FR-MODEL-3** 模型目录解析顺序：
  1. `--model-dir`
  2. `PAPERLIT_MODEL_DIR`
  3. Nix wrapper 注入的 store 路径
  4. `~/shared/paperlit/models/<model_id>/<version>/`
  5. 报错，并提示修复方式。
- **FR-MODEL-4** Nix 模式：构建期下载 `model.onnx` 与 `tokenizer.json`，校验 SHA-256；模型进入 store。
- **FR-MODEL-5** 开发模式：`paperlit model fetch` 可下载到 `--dest` 或默认共享目录；校验、加锁、原子写。
- **FR-MODEL-6** `model-info` 输出：目录、model_id、dim、SHA-256、license、是否只读、来源（store/shared）。
- **FR-MODEL-7** 模型变更必须触发 reindex；索引记录 model hash/dim/chunk_config。
- **FR-MODEL-8** `doctor` 检测模型缺失、哈希不符、索引与模型不匹配。
- **FR-MODEL-9** 模型缺失时给出明确修复命令，不得静默降级。
- **FR-MODEL-10** 不把模型放进 git。
- **FR-MODEL-11** 禁止 llama.cpp/GGUF；禁止构建期模型转换。
- **FR-MODEL-12** 固定模型来源：`Xenova/multilingual-e5-base` 的 `onnx/model_fp16.onnx` + `tokenizer.json`。

### FR-TUI：交互终端

- **FR-TUI-1** `paperlit tui` 提供文献库/分组、文献、详情和附件面板。启动不联网，不自动入库。
- **FR-TUI-2** 焦点和弹窗决定按键语义；支持本地精确/语义、显式远端检索、缓存与入库、分组及其成员管理。
- **FR-TUI-3** 默认 `open` 打开 PDF、Markdown，支持 TOML 配置分类型命令和自定义快捷命令。参数逐个传递，不拼接 shell 字符串。附件打开器 `open`、`xdg-open` 静默独立运行，不接管终端；自定义快捷键和交互命令仍可使用终端。
- **FR-TUI-4** 远端搜索期间 Esc 终止本次查询各个来源及其辅助进程，保持原列表，允许立即重新检索。
- **FR-TUI-5** 精选文献仅包含手动加星条目。本地文献或远端缓存按 `c` 切换星标，状态持久保存到 `tags` 的 `paperlit:favorite` 标签。取消星标不删除条目、附件或其他标签；星标与检索、来源、状态和分组独立。
- **FR-TUI-6** 默认打开“本地文献库”，只含 `curated`。远端结果按 `g` 持久保存为 `remote-cache`，不改变命令行 `grab` 的临时抓取语义。远端结果或缓存按 `i` 正式入库，`I` 额外加星。缓存转入本地复用原 work 和附件；入库后 `f` 或 `/` 立即可查。
- **FR-TUI-7** “# 未分组”动态显示没有任何分组关系的本地文献。加入任一组或离开最后一组时自动更新，不创建真实分组。
- **FR-TUI-8** 左栏 n 新建、e 编辑、d 删除自定义组，删除时显示组名和成员数，只有 y 确认；删除后切到“# 未分组”。文献、附件面板的 n/e/d 各自作用于文献和附件，优先于自定义命令。
- **FR-TUI-9** 本地文献和远端缓存每篇可保存一条短备注（`meta` 中的 `remark:<work_id>`），在详情顶部显示。按 `b` 编辑，Enter 保存，Esc 取消，空白保存即删除。备注独立于笔记附件、分组、星标、正文版本与检索，缓存转入本地后保留。不自动缓存或入库，不在事件日志中保存备注内容。
- **FR-TUI-10** 选中本地文献或远端缓存按 `P` 拉取缺失 PDF；已有 PDF 时显示确认弹窗，只有 `y` 才重新拉取。后端在独立进程组运行并可通过 Esc 取消；弹窗等待人工验证期间终端保持响应，完成后刷新当前文献。远端未缓存结果需先 `g`/`i`。未配置或无效真实 Chrome 路径时失败，并提示按 `5` 打开设置页。
- **FR-TUI-11** 按 `5` 打开独立全屏设置页，与 1–4 主屏切换；`Esc` 或 `1–4` 返回主屏并保留原文献库、选中项和滚动位置。可编辑项：`chrome_path`、`browser_timeout`（0–86400 秒）、`remote_source`、`grab_dir`、`allow_browser`；`Enter` 编辑或切换布尔项，`j/k` 选择，`R` 重新读取；显示每项来源（内置默认/Nix 默认/用户/环境变量）、Chrome 路径可用性以及只读的数据目录、数据库、模型目录、浏览器缓存和配置文件路径。
- **FR-TUI-12** 全局设置只保存在 TOML，不写入 `catalog.db`。Home Manager 管理只读的 `$XDG_CONFIG_HOME/paperlit/config.toml`，同目录 `settings.toml` 为用户覆盖层。优先级为环境变量 > settings.toml > config.toml > 内置默认。设置页和 `remote --default` 只写 settings.toml，保留注释和自定义命令，未知键由解析报错；用户文件是符号链接时拒绝覆盖。
- **FR-TUI-13** 底栏按焦点与文献状态显示局部操作，帮助按面板分区。`c/b/a` 以及远端结果的 `g/i/I`、缓存的 `i/I` 仅在 2 文献和 3 详情生效；`p/m` 在 2–4 打开 PDF/当前 Markdown；`o` 只打开选中附件，`v` 是 Home Manager 配置的 Vim 命令，两者与 `P/D/M/U`（拉 PDF、拉远端 Markdown、从 PDF 生成、恢复上版）仅在 4 附件生效。

- **FR-TUI-14** 仅在 `2 文献` 按 `n` 新建本地文献，默认独立笔记，也可选论文。只需标题，作者和四位年份可空。无需附件，不生成空文件；保存后选中新文献（`curated`、`source=origin=local`）。同名分配不同的稳定编号，不能占用已有或归档编号。
- **FR-TUI-15** 在 `2 文献` 按 `e` 编辑任意已入库文献的标题、作者和年份，保留编号、类型、来源、其他元数据和附件。旧标题保留为别名，精确检索立即更新。手工修改后重新扫描原路径不覆盖这三项。远端缓存不能编辑，入库后才可编辑。
- **FR-TUI-16** 在 `2 文献` 按 `d` 可删除本地文献或远端缓存，仅 `y` 确认，执行归档而非物理删除。保留文件及关联、分组关系、备注、星标和来源；列表、分组人数、检索和语义覆盖率不计归档项。重新扫描原路径不复活。未缓存的远端结果不能编辑或删除。提交前重查状态，避免把其他终端刚入库的缓存误归档。

### FR-CLI：命令行与机器接口

```text
paperlit init
paperlit ingest [PATH] [--dry-run] [--json]
paperlit find <query> [--all] [--limit N] [--json]
paperlit get <work_id> [--pdf|--md|--note] [--json]
paperlit search <query> [--limit N] [--json]
paperlit remote <query|id> [--json]
paperlit grab <remote-id> [--dest <dir>] [--json]
paperlit promote <remote-id> [--curate] [--json]
paperlit curate <work_id>
paperlit fetch-pdf <work_id> [--force] [--no-browser] [--json]
paperlit fetch-md <work_id> [--json]
paperlit group add <name> --description <text> [--json]
paperlit group list [--json]
paperlit group show <name> [--json]
paperlit group rm <name> [--json]
paperlit group add-work <name> <work_id> [--json]
paperlit group remove-work <name> <work_id> [--json]
paperlit doctor [--json]
paperlit stats [--json]
paperlit reindex [--semantic|--exact] [--json]
paperlit link <work_id> --title/--doi/--arxiv/--alias/--file ...
paperlit model fetch [--dest <dir>] [--json]
paperlit model-info [--json]
paperlit version
```

- **FR-CLI-1** 除交互式 `tui` 外，所有命令支持 `--json`。
- **FR-CLI-2** 退出码：`0` 成功；`1` 通用；`2` 用法；`3` 未找到；`4` 索引/模型不可用；`5` 远端/网络。
- **FR-CLI-3** 结果 JSON 至少含 `work_id`、`title`、`source`、`status`、`origin`、`paths`、`score`、`match_reason`、`snippet`、`coverage`。
- **FR-CLI-4** 默认人类可读；`--json` 用于程序。
- **FR-CLI-5** 命令名 `paperlit`；可选别名 `lit`。

### FR-SKILL：agent 集成

- **FR-SKILL-1** 提供 `paperlit` skill（不以 `orx-` 开头）。
- **FR-SKILL-2** 先 `find`/`search`；本地未命中才 `remote`；远端必须 `[REMOTE]`。
- **FR-SKILL-3** 不直接调用 `orx discover`；统一走 `paperlit remote`。
- **FR-SKILL-4** 不自动 promote。
- **FR-SKILL-5** 可通过 `orx skills add` 注册；pi 侧可安装同名 skill/extension。
- **FR-SKILL-6** 项目级 `AGENTS.md`/custom instructions 可加“本地优先”硬规则。
- **FR-SKILL-7** skill 是契约，不是搜索引擎。

### FR-MAINT：维护

- **FR-MAINT-1** `doctor` 检查缺失文本、孤儿文件、重复哈希、别名冲突、索引版本、模型哈希。
- **FR-MAINT-2** `stats` 输出 coverage、works/files 数、`text_status` 分布、索引大小、模型信息。
- **FR-MAINT-3** `reindex` 可只重建 exact 或 semantic。
- **FR-MAINT-4** schema/index 版本化；升级可回退或重建。
- **FR-MAINT-5** 写操作原子化。

## 7. 非功能需求

- **NFR-1 构建形态**：Rust 主程序在发布时从源码构建一次；文档转换由 Nix 打包的 vendored MarkItDown 提供；模型为外部 ONNX 资产。不依赖 Docker/PostgreSQL/外部模型服务。
- **NFR-2 模型**：预构建 ONNX fp16；构建期下载并校验；运行时不下载。
- **NFR-3 离线**：本地 `find/search/get` 在断网时完整可用。
- **NFR-4 平台**：Linux x86_64（NixOS/WSL）优先；macOS 可选。
- **NFR-5 性能**：
  - exact p95 < 50 ms（5k works）；
  - semantic p95 < 300 ms（5k chunks，CPU）；
  - 冷启动 < 500 ms（模型可懒加载）；
  - ingest 25 PDF + 17 md < 5 min。
- **NFR-6 体积**：Rust 二进制 ≤ 30 MB；ONNX fp16 模型 ≈ 530 MB；tokenizer ≈ 17 MB；Nix closure 另计并记录。
- **NFR-7 内存**：查询峰值 < 1 GB；ingest 峰值 < 2 GB。
- **NFR-8 隐私**：无 telemetry；默认不发网络请求；不读取无关目录。
- **NFR-9 完整性**：ingest 只读原文件；不移动/删除；写操作原子化。
- **NFR-10 可复现**：`Cargo.lock`、ONNX Runtime 版本、模型 SHA-256、tokenizer SHA-256、MarkItDown 版本、schema 版本全部固定。
- **NFR-11 许可**：模型 MIT、MarkItDown MIT、ONNX Runtime MIT、crate 许可兼容；附 attribution。
- **NFR-12 可测试**：单元 + 集成 + 固定查询集；必须有断网测试。
- **NFR-13 Nix**：项目 flake 提供 `devShell`；宿主 flake 从 Release 安装并下载模型；`nix build` 可复现。
- **NFR-14 兼容**：SQLite 可迁移；索引可删重建；索引格式不是长期 API。
- **NFR-15 共享目录**：支持只读/可写；并发 fetch 加锁；路径可配置。
- **NFR-16 构建时间**：无模型转换；首次构建主要是 Rust + ONNX Runtime，明显短于 GGUF 方案。

## 8. 语义模型与推理

### 8.1 决定

- 模型：`Xenova/multilingual-e5-base` 的预构建 **ONNX fp16**。
- 推理：**ONNX Runtime**。
- 模型不内嵌；Nix 构建期下载并校验。
- 共享目录仅作覆盖/开发。
- **不使用 llama.cpp、GGUF、torch、transformers。**

### 8.2 模型 manifest

```json
{
  "model_id": "multilingual-e5-base",
  "version": "2026-11-25",
  "dim": 768,
  "max_tokens": 512,
  "pooling": "mean",
  "normalize": true,
  "query_prefix": "query: ",
  "passage_prefix": "passage: ",
  "license": "MIT",
  "source": "Xenova/multilingual-e5-base",
  "hf_revision": "1ec9243030a27d1a115d5c340572074c125b58b2",
  "files": [
    {
      "name": "model.onnx",
      "sha256": "5d760477f691b665da2b94e1528eb6938b795f76064d9392e6af7118b8a3f54a"
    },
    {
      "name": "tokenizer.json",
      "sha256": "62c24cdc13d4c9952d63718d6c9fa4c287974249e16b7ade6d5a85e7bbb75626"
    }
  ]
}
```

### 8.3 Spike 结果

| 模型 | 大小 | top-1 | top-3 | MRR | 与 fp32 cosine |
|---|---:|---:|---:|---:|---:|
| ONNX fp32 参考 | 449 MB | 0.500 | 0.917 | 0.715 | — |
| **ONNX fp16（选定）** | **225 MB** | **0.500** | **0.917** | **0.715** | **1.0000** |
| ONNX quantized | 113 MB | 0.417 | 0.917 | 0.646 | 0.9963 |

fp16 与 fp32 的逐条排名完全相同。量化版有明显下降，因此不选。

### 8.4 为什么放弃 llama.cpp/GGUF

- 第三方 GGUF 全部不可用：
  - `cstr`：缺 `bert.attention.causal`；补 key 后 tensor 形状不兼容。
  - `keisuke-miyako`：tokenizer 为 `bert-bpe`，top-1 仅 0.167。
  - `milimyname`：加载后 ggml abort。
- 自转 GGUF 虽与 fp32 一致，但需要 torch/transformers、构建期转换、pin 更多版本；收益只是把 225MB 换成 127MB。
- 预构建 ONNX fp16 已经与 fp32 完全一致，且不需要转换。

### 8.5 ONNX 推理契约

- 输入：`input_ids`、`attention_mask`、`token_type_ids`（int64）。
- 输出：`last_hidden_state`（`[batch, seq, 768]`）。
- 池化：masked mean pooling。
- 归一化：L2。
- 相似度：余弦。
- 前缀：query/passage 分别加 `query: ` / `passage: `。

### 8.6 切块与索引

- chunk 约 400 tokens，重叠 64，最大 500。
- 保留 `work_id`、`file_id`、`ordinal`、`page`、`char_start/char_end`。
- 向量 L2 normalize；余弦相似度。
- 存储：SQLite BLOB（float32 或 int8 + scale）。
- 检索：暴力全量余弦；v1 不引入 ANN/向量数据库。
- 同一 work 多 chunk 去重聚合。
- 索引记录 model_id/model_sha256/dim/chunk_config/schema_version。

## 9. 数据模型（概念）

```text
works(
  work_id, kind, title, title_norm, year, venue,
  doi, arxiv_id, openalex_id, abstract,
  status, origin, created_at, updated_at, curated_at
)

authors(work_id, position, name, name_norm)

aliases(work_id, alias, alias_norm, kind)

files(
  file_id, work_id, role, path, sha256, bytes, pages,
  text_status, text_quality, version, added_at
)

chunks(
  chunk_id, file_id, work_id, ordinal, page,
  char_start, char_end, text, vector, dim, model_id
)

tags(work_id, tag)

groups(group_id, name, name_norm, description, created_at, updated_at)
work_groups(work_id, group_id, added_at)

events(id, ts, action, work_id, detail_json)
```

不变式：

- `work_id` 创建后不可变。
- `doi`/`arxiv_id` 非空时唯一。
- `curated` 至少有一个 pdf 或 md。
- 语义索引只含 `status=curated AND text_status=available`。
- `origin` 不可改写；promote 只改 `status`。
- 删除为 `archived`，不物理删除。
- group name 唯一；删除组只删成员关系。
- `grab` 不产生任何 catalog 行。
- 官方附件字段（PDF pull / Markdown pull / Markdown generation）可删除后重建；删除只移除 `files` 关联，磁盘文件保留；用户附件删除后不自动重建。

## 10. 目录与数据位置

```text
~/paperlit/
  REQUIREMENTS.md
  vendor/markitdown/           # vendored MarkItDown v0.1.4
  spike/                       # M2 证据与脚本

~/papers/                      # 历史语料，保留原件，不再默认扫描

~/shared/paperlit/models/      # 开发/覆盖用模型目录
  <model_id>/<version>/
    model.onnx
    tokenizer.json
    model.json
    LICENSE

$XDG_DATA_HOME/paperlit/       # 运行数据
  catalog.db
  library/                     # 默认语料根
    pdf/
    md/
    notes/
    inbox/
  attachments/<work_id>/import-<随机标识>/  # 面板导入的用户附件副本
  text/                        # 生成的 Markdown
  remote/<source>/<id>.md
  cache/
  logs/

$XDG_CONFIG_HOME/paperlit/config.toml    # Home Manager 管理的默认设置（只读）
$XDG_CONFIG_HOME/paperlit/settings.toml  # 用户设置与外部命令；TUI 只写这里
$XDG_CACHE_HOME/paperlit/browser/      # 浏览器会话/真实 Chrome 独立 profile
/tmp/paperlit-grab/            # grab 默认落盘（可 --dest / PAPERLIT_GRAB_DIR 或 grab_dir）
  <source>/<id>/
    report.md
    paper.pdf
    paper.md
```

- 语料根 `PAPERLIT_ROOT`，默认取数据目录下的 `library/`；数据目录 `PAPERLIT_DATA`；模型目录 `PAPERLIT_MODEL_DIR`。
- 设置文件与数据库分开：Nix 默认 `$XDG_CONFIG_HOME/paperlit/config.toml`（可用 `PAPERLIT_SYSTEM_CONFIG` 覆盖路径），用户文件 `$XDG_CONFIG_HOME/paperlit/settings.toml`。环境变量 `PAPERLIT_CHROME_PATH`、`PAPERLIT_BROWSER_TIMEOUT`、`PAPERLIT_GRAB_DIR`、`PAPERLIT_NO_BROWSER`、`PAPERLIT_REMOTE_SOURCE` 覆盖对应设置。
- v1 默认不往语料目录写派生文件；`--write-md` 才写。
- catalog 不放进 `~/papers` 的 git 仓库。

## 11. 来源契约

### 11.1 输出

```text
[LOCAL·curated]   guo2019fgf  Fractional Gaussian Fields...  (md/guo19-...md)
[LOCAL·promoted]  seyb24     From microfacets...             (origin=remote:openalex:10.1145/...)
[LOCAL·note]      —          FGF reading notes              (notes/guo2019fgf.md)
[REMOTE·alphaXiv] 2604.13191 ...                             (未入库)
```

### 11.2 规则

1. 本地语义索引只含 curated；远端结果不进入。
2. `find/search` 默认只返回 curated；`--all` 才显示 remote-cache/stub。
3. `remote` 结果必须带 `[REMOTE]`，默认不写 catalog。
4. `promote` 是唯一入库通道；`origin` 保留；写 `events`。
5. 任何回答不得把远端结果说成本地 `curated` 文献。

### 11.3 Promote

```text
paperlit remote "<query>"             # 只读；[REMOTE]
paperlit promote <remote-id>          # status=remote-cache
paperlit promote <remote-id> --curate # status=curated（显式）
paperlit curate <work_id>             # remote-cache -> curated
```

## 12. 构建、Nix 与模型

### 12.1 一般约束

- Rust stable；`rust-toolchain.toml`；`Cargo.lock`。
- 发布端用 `cargo build --locked --release`，打包程序、转换脚本、模型清单、许可证与 skill。
- 项目 flake 提供 `devShells.<system>.default`，宿主 flake 提供 `packages.x86_64-linux.paperlit`、`checks.x86_64-linux.paperlit` 和 overlay。
- 部署用 `fetchurl` 锁定 GitHub Release 和 SHA-256；Nix 修正 ELF 解释器与运行库路径。
- 文档转换：vendored `vendor/markitdown` + `pdfminer.six`。
- 模型：构建期 `fetchurl` 下载 ONNX + tokenizer，校验 SHA-256，安装到 store。
- 推理：Nix 提供 `onnxruntime`；Rust `ort` crate 使用 `load-dynamic`/`ORT_DYLIB_PATH`，或退回 Python helper。
- wrapper 注入 `PAPERLIT_MODEL_DIR`、`PAPERLIT_PDF2MD`、`ORT_DYLIB_PATH`；不硬编码用户 home。

### 12.2 构建期模型下载

```text
fetchurl model_fp16.onnx   → $out/share/paperlit/models/multilingual-e5-base/<version>/model.onnx
fetchurl tokenizer.json    → $out/share/paperlit/models/multilingual-e5-base/<version>/tokenizer.json
sha256 校验
```

- 固定 `Xenova/multilingual-e5-base` 的 revision、文件名、SHA-256。
- 不运行转换；不引入 torch/transformers。
- 模型 license/attribution 随 `LICENSE` 安装。
- 下载失败或 hash 不符即 build fail。

### 12.3 文档转换 helper

- 原生 PDF 组件位于 `scripts/pdf_native/`，开发依赖用 `scripts/setup-pdf.py` 按固定摘要获取。后备为 vendored MarkItDown v0.1.4（MIT）。
- 本地 patch：`PdfConverter` 输出 `## Page N`。
- 依赖：`pdfminer.six`、`magika`、`markdownify` 等；由 Nix 打包。
- Rust 主程序通过 `PAPERLIT_PDF2MD` 调用 helper；helper 不联网。
- 不引入 `pymupdf4llm`。

### 12.4 ONNX Runtime 集成

- 首选：Rust `ort` crate + `tokenizers` crate。
- `ort` 使用 `load-dynamic`，运行时从 `ORT_DYLIB_PATH` 加载 Nix 的 `libonnxruntime.so`。
- 若链接/打包不可行：退回受控 Python helper，使用 `onnxruntime` + `tokenizers`。
- 模型只加载一次；查询复用 session。
- 失败时明确报错，不静默降级。

### 12.5 体积

- Rust 二进制 ≤ 30 MB stripped。
- ONNX fp16 模型 ≈ 530 MB；tokenizer ≈ 17 MB。
- Nix closure 另计；`stats` 显示模型/索引占用。
- `model-info` 显示路径、大小、哈希、license、ONNX Runtime 版本。

## 13. 验收标准

### 13.1 资产

- `paperlit ingest ~/papers` 报告 25 PDF、17 md、work 数正确。
- 原文件 mtime/内容不变；重复哈希被报告。
- `doctor` 列出缺失文本、孤儿文件、别名冲突、索引版本。

### 13.2 精确

- `find seyb24` 命中 pdf + md。
- `find "Guo 2019 fractional"` 命中。
- `find 10.1145/3306346.3323031` 命中。
- 结果带 `match_reason`；未命中退出码 3。

### 13.3 文档转换

- 电子版 PDF 生成 Markdown；
- 输出含 `## Page N`；
- 扫描版标 `low_quality`，不崩溃；
- helper 由 Nix 提供；无运行时 pip 安装。

### 13.4 语义

- 模型缺失时 `search` 明确报错并给出修复命令。
- `search "one-point scale independence"` 命中 Davis 2004。
- `search "相关介质的分数高斯场"` 命中 Guo 2019。
- 输出 coverage。
- 断网时 semantic 仍可用；Khoj 不参与。
- fp16 ONNX 与 fp32 参考排名一致（spike 已验证）。

### 13.5 来源

- `remote` 带 `[REMOTE]`。
- `promote` 后 `origin` 仍为 remote；`curate` 后进入本地索引。
- 本地 `search` 不返回 remote-cache。

### 13.6 构建

- `nix develop` 可用。
- 宿主 flake 的 `nix build .#paperlit` 成功；不触发 Rust 编译。
- 构建期下载 ONNX/tokenizer 并校验 SHA-256。
- 不构建/转换模型；不需要 torch/transformers。
- 运行时 `model-info` 指向 store；`PAPERLIT_MODEL_DIR` 可覆盖。
- `nix build` 后断网运行 `find/search` 正常。
- `ldd` 无意外动态依赖；closure 体积/构建时间记录。

## 14. 里程碑

| 阶段 | 内容 | 状态 |
|---|---|---|
| M0 | 需求书 | 完成 v0.6 |
| M1 | Rust 骨架 + catalog + exact | 待开始 |
| M2 | 模型 spike + 文档转换 spike | **完成**（见 `spike/SPIKE.md`） |
| M3 | PDF→Markdown + chunk + embedding + semantic | 待开始 |
| M4 | 来源/promote/remote | 待开始 |
| M5 | skill + orx/pi 集成 | 待开始 |
| M6 | flake 打包 + vendor | 待开始 |

## 15. 已确定 / 后续优化

### 已确定

- 模型：`Xenova/multilingual-e5-base` ONNX fp16。
- 推理：ONNX Runtime。
- 文档：vendored MarkItDown v0.1.4 + PDF 页号 patch。
- 数据：`$XDG_DATA_HOME/paperlit`。
- `work_id`：首作者+年份+短标题，冲突加 `-2`。
- chunk：400 tokens / overlap 64 / max 500。
- 远端缓存：只缓存 promote 的条目。
- 跨语言：中→英必须；其他 best-effort。
- v1 不做 `--include-remote`。

### 后续优化

- 更高质量的 rerank（可选）。
- OCR（扫描版）。
- 更细的 PDF 版面/公式保留。
- 模型更新与 reindex 自动化。
- 如果 ONNX Runtime 的 Rust 绑定有问题，切换到受控 Python helper。

## 16. 风险

- **ONNX Runtime 原生依赖**：Nix 打包/动态加载需要验证；有 Python helper 兜底。
- **预构建 ONNX 的来源**：Xenova 的转换版需确认 license/model card；源模型 MIT。
- **模型体积**：225MB，比量化版大；不选量化是因为质量下降。
- **PDF 文本质量**：双栏、公式、扫描版会降低检索质量；需 `text_quality`。
- **跨语言质量**：中文 query 对英文文档的召回需在真实语料上继续验证。
- **技能竞争**：orx 内置 `orx-lit-review` 可能抢先；需要项目级硬规则。
- **数据完整性**：ingest/升级必须原子化。

## 17. 附录 A：skill 草案

```markdown
---
name: paperlit
description: 本地文献优先检索：先精确查询和本地语义搜索，再考虑远端；所有结果必须标注来源。
---

# paperlit

1. `paperlit find "<标题/作者/别名/DOI/arXiv>" --json`
2. 概念性问题：`paperlit search "<问题>" --json`
3. 本地命中：读本地 md/笔记，引用 `[LOCAL·curated]` / `[LOCAL·note]` 和路径。
4. 本地未命中：明确说“本地没有”，再 `paperlit remote "<query>" --json`；
   每个远端结果必须标 `[REMOTE·<source>]`。
5. 不直接调用 `orx discover`；统一走 `paperlit remote`。
6. 不自动 promote；只有用户明确要求时才 `promote`/`curate`。
7. 回答保留 `source`、`status`、`origin`、`coverage`。
```

## 18. 当前交付物

- `~/paperlit/REQUIREMENTS.md`（本文档）
- `~/paperlit/vendor/markitdown/`（vendored MarkItDown v0.1.4）
- `~/paperlit/spike/SPIKE.md` + spike 脚本/结果

> 下一步：M1（Rust 骨架 + catalog + exact）。M2 已完成，不再重复 spike。
