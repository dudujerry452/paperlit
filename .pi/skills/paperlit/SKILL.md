---
name: paperlit
description: 本地文献优先检索契约。回答任何论文/文献问题前，先运行 `paperlit find`（精确）和/或 `paperlit search`（语义）查本地；本地明确没有才用 `paperlit remote`，远端结果必须标 `[REMOTE]`；`grab` 只把远端 PDF/Markdown 抓到 /tmp 不入库；绝不自动 promote。适用于论文查找、概念/跨语言检索、定位本地 PDF 与笔记、判断某篇论文是否已在本地库。
license: MIT
compatibility: 需要 paperlit CLI。Nix 安装版在 PATH 上并自带模型与 ONNX Runtime；开发版用 ~/paperlit/bin/paperlit，语义命令需要 nix develop。
---

# paperlit — 本地优先文献检索

这是契约，不是搜索引擎。只要问题涉及论文、文献、PDF、笔记或“有没有这篇”，先按本文件执行。

## 0. 命令入口

```sh
if command -v paperlit >/dev/null 2>&1; then
  PL=paperlit                    # Nix 安装版；wrapper 已注入模型/ORT
else
  PL="$HOME/paperlit/bin/paperlit"   # 开发版
fi
```

- `find` / `read` / `get` / `remote` / `grab` / `promote` / `curate` / `group` 可直接用 `$PL`。
- 开发版的 `remote` / `grab` / `promote` 原生请求各来源，无需 `orx`；PDF 用 `curl` 续传，`grab` 无需 catalog。
- `search` / `reindex --semantic` 需要 ONNX Runtime：
  - Nix 安装版直接运行 `"$PL" search ...`（wrapper 已设置 `ORT_DYLIB_PATH`）。
  - 开发版若提示 `ORT_DYLIB_PATH`，用：
    ```sh
    cd "$HOME/paperlit"
    nix develop --command "$PL" search "<问题>" --json
    ```

不要直接调用 `orx discover` 或 `orx paper`。远端统一走 `paperlit remote`。

## 1. 先精确查询

```sh
"$PL" find "<标题 / 作者 / 别名 / DOI / arXiv / 文件名>" --json
```

- 命中：带 `match_reason`，继续第 3 步。
- 退出码 `3`：本地没有精确结果，继续第 2 步。
- 退出码 `4`：catalog 未初始化；明确报告，不要假装查过。

## 2. 概念/跨语言问题，再查本地语义

```sh
nix develop "$HOME/paperlit" --command "$PL" search "<自然语言问题>" --json
```

- ASCII 单 token（如 `fractional`）默认自动走精确/FTS；中文短语和多词 query 走语义；要强制向量用 `--mode semantic`。
- 多词/自然语言 query 走语义；返回 `coverage` 与 `match_reason=semantic(...)`。
- 退出码 `4`：语义索引/模型不可用。明确说“本地语义索引不可用”，退回 `find`；不要静默假装成功。
- 退出码 `3`：本地语义没有结果，继续第 4 步。

`search` 只索引 `curated` 本地内容；`remote-cache` 不在本地索引中。

## 3. 读 Markdown（热路径）

`paperlit read` 是默认入口：接受 work_id、标题、别名、DOI、arXiv 或文件名。

```sh
"$PL" read "<work_id / 标题 / 别名 / DOI / 文件名>" --path
"$PL" read "<...>"            # 直接打印内容
```

- `--path` 只输出 Markdown 路径，适合 agent 接着用 read 工具打开。
- 默认优先全文（`md` / `remote-report`）；只有 `--note` 才读笔记。
- 如果 work 只有笔记、没有全文，`read` 会自动回退到笔记。
- 笔记本身也是 curated work，会被 `find` / `read` 匹配；标题/别名叫 “Heat Kernel Textures” 的笔记可以直接 `read` 到。
- 有全文又有笔记的论文：默认读全文，`--note` 读笔记。
- `remote-cache`：直接用 work_id 可以读；用标题查要加 `--all`（默认仍是 curated-first）。

需要文件元数据（pdf/md/note 全部路径）时才用：

```sh
"$PL" get <work_id> --json
```

引用时保留：

```text
[LOCAL·curated]  guo2019fgf  Fractional Gaussian Fields...  (md/guo19-...md)
[LOCAL·promoted] zhao2026ngt Non-Gaussian transport...      (origin=remote:alphaxiv:...)
[LOCAL·note]     —           FGF reading notes              (notes/guo2019fgf.md)
```

回答中至少保留 `work_id`、`source`、`status`、`origin`、`coverage`（语义结果）和本地路径。
摘要/引用必须来自返回的 `snippet` 或你实际读到的文件，不要编造标题、作者、年份。

## 4. 本地明确没有，才走远端

先说清楚“本地没有”，然后：

```sh
"$PL" remote "<query>" --json
```

- 结果必须带 `[REMOTE·<source>]`，例如 `[REMOTE·alphaxiv]`。`keyword` 和 `embedding` 是查询策略，不是来源；后续用返回的 `source:id`，例如 `alphaxiv:2610.40113`。
- 绝不能把远端结果说成本地精选。
- 退出码 `3`：远端无结果；`5`：网络/请求失败。两者必须区分。
- 远端结果默认只读，不写入 catalog。

### 多来源检索

新版 `remote --source openalex,pubmed` 可并行查指定来源，`--source all` 包含需人工验证的知网。无参数时使用当前偏好，出厂值 keyword。只在用户明确要求改变持久偏好时使用 `remote --default`。看标准错误中的来源状态，部分失败不能当成该来源没有文献。多源命中时，`matched_sources` 可查各来源可用编号；按指定 `source:id` 取一篇即可。

支持每源时限的版本中，`remote` 单源、多源和编号详情都限时：知网 30 秒（含人工验证），其他来源 15 秒。`timeout` 是请求失败，不是该来源无结果；仍保留其他来源命中。`grab` 不套用搜索时限。

### 知网（CNKI）

本地无匹配后，NixOS 安装版从 v0.3.0 起可直接使用 `paperlit remote --source cnki "关键词或题名" --json`。在开发仓库的 `nix develop .#cnki` 环境使用 `bin/paperlit remote --source cnki "关键词或题名" --json`。有知网期刊官网文章 URL 时可直接用 `remote <URL>` 获取稳定编号；`grab cnki:<id>` 仍是临时文件。区分主站拒绝访问、人工验证、无结果。验证码由用户在弹窗中完成，命令等待并自动恢复，不另开同一批请求。不要展示临时签名链接或会话文件。旧版系统命令可能没有此来源。

## 4.5 抓取到临时目录（grab，不入库）

`remote` 只给题录。想在本地直接看某篇远端论文的 PDF/Markdown、但还**不打算入库**时用 `paperlit grab`：

```sh
"$PL" grab <source:id> [--dest <dir>] [--json]
```

- 输入与 `promote` 相同：`source:id` / DOI / arXiv / OpenAlex `W…` / PMID；**不接受自然语言检索词**——先 `remote` 拿到 id，再 `grab`。
- 默认写入 `$PAPERLIT_GRAB_DIR` 或 `/tmp/paperlit-grab/<source>/<id>/`：
  `report.md`（题录+摘要）、`paper.pdf`（若远端有 OA PDF）、`paper.md`（PDF 转换或远端全文）。
- 复用 promote 的回退链：远端文本只有摘要时用 PDF 转 Markdown；PDF 下载/转换失败只 warning，不阻断。
- **完全不写 catalog**：不建 `work_id`、不写 `works/files/events`、不重建索引，也不需要 `init`。
- 输出仍是 `[REMOTE·<source>]` 语义，并注明“未入库”。要入库必须另行 `promote`/`curate`。
- 退出码：`2` id 非法，`5` 网络/请求失败。

## 4.6 分组（group，只是组织层）

```sh
"$PL" group add <name> --description "<text>"
"$PL" group list [--json]
"$PL" group show <name> [--json]
"$PL" group add-work <name> <work_id>
"$PL" group remove-work <name> <work_id>
"$PL" group rm <name>
```

- 每个组有 `name` 和 `description`；一个 work 可属于多个组。
- 分组不改变 `status`/`origin`，不影响 `find`/`search`/`read` 的排序或过滤，也不触发 promote/curate。
- `group rm` 只删组和成员关系，不删 work；不修改 `~/papers`。
- 支持分组管理的 TUI 在左栏按 `n` 新建、`e` 编辑、`d` 后 `y` 确认删除，在 `2/3` 按 `a` 调整成员。最后一个组被删后，本地文献进入“# 未分组”；其他分组和远端缓存状态保留。

## 5. promote/curate 只能由用户显式要求

禁止自动 promote，禁止因为“结果看起来相关”就入库。

```sh
"$PL" promote <source:id> --json            # status=remote-cache
"$PL" promote <source:id> --curate --json   # 用户明确要求直接 curated
"$PL" curate <work_id> --json               # remote-cache -> curated
"$PL" fetch-pdf <work_id> [--force] --json    # 为已有文献重拉 PDF，不新建 work
```

- `promote` 会尝试下载 PDF；如果远端英文文本只有摘要，会用 PDF 转 Markdown。
- PDF 下载会写 `.part` 并续传；失败只 warning，别因此声称有全文。
- 标题抽取错误（`arXiv preprint`、期刊头、`GitHub:` 链接等）用
  `"$PL" link <work_id> --title "<正确标题>"` 修正；旧标题保留为别名，`group show` 会显示新标题。
- `grab` 落盘不等于 promote：`/tmp/paperlit-grab` 的内容不是 catalog 资产，不得用 `[LOCAL·*]` 标签。
- PDF 下载失败不阻断入库，但会 warning；不要因此声称有全文。
- `origin` 永远保留 `remote:<source>:<id>`，curate 也不改写。
- 普通 promote 后仍是 `remote-cache`；显式转为 `curated` 后，远端来源的文献才标为 `[LOCAL·promoted]`。
- `2 文献` 按 `n` 可只填标题新建独立笔记（可切换为论文），无需先创建文件；之后可在 `4 附件` 按 `n` 复制导入。没有附件的文献不代表有可读正文。仅已入库文献可用 `e` 编辑标题、作者、年份。按 `d` 再按 `y` 可归档本地文献或远端缓存，保留文件和关联；目前不能直接恢复。缓存不可编辑，纯远端搜索结果不可编辑或删除。不得自动新建、编辑、归档或入库。
- 在终端界面选中本地文献或远端缓存，按 `b` 编辑短备注，Enter 保存，Esc 取消，清空后保存可删除。备注只在库内按文献编号保存，与 `read --note` 读取的笔记附件不同，不参与检索。
- 终端界面的“精选文献”仅指手动星标，不代表 `curated`。终端界面按 `g` 存远端缓存（不同于命令行 `grab`），`i` 将远端结果或缓存正式入库，`I` 入库并加星，`c` 切换星标。“# 未分组”是无分组的本地文献视图。加星不改变默认检索范围，不能据此自动执行 curate。
- 未经用户要求，不要运行 `ingest`、`reindex`、`promote`、`curate`，也不要自动 `fetch-pdf`。
- 用户明确要求重新拉取某篇已有文献的 PDF、但不新建文献时用 `"$PL" fetch-pdf <work_id>`（TUI 大写 `P`）。已有 PDF 需用户确认后加 `--force`；新 PDF 另存，旧 PDF、报告和版本保留。下载先走普通 HTTP，遇到 Cloudflare 或登录墙会使用设置页配置的真实 Chrome（Patchright 驱动）弹出可见窗口，需用户在窗口中手工验证；`--no-browser`、`PAPERLIT_NO_BROWSER=1` 或设置 `allow_browser = false` 可禁用。未配置或无效的真实 Chrome 路径会失败并提示按 `5` 打开设置页，不得静默改用内置 Chromium。无图形环境会报错，不能当作成功。TUI 详情会显示缺少 PDF 的失败类别；语义索引不会自动重建。
- 附件分官方字段附件和用户导入附件。官方字段为 PDF pull（远端 PDF）、Markdown pull（远端 Markdown 报告）和 Markdown generation（由 PDF 生成的 MD）；删除只解除 catalog 关联，磁盘文件保留，可在附件面板按 Enter 重建。PDF pull 用 `fetch-pdf`/TUI `P`，Markdown pull 用 `fetch-md <work_id>`/TUI `4` → `D`（已有远端报告需 `y` 确认）或缺失占位 Enter，Markdown generation 用 `regen-md`/TUI `M`；没有可用 PDF 时 `regen-md`/`M` 会自动先拉取 PDF 再生成。用户导入附件删除后不会自动重建，也不要擅自修改官方附件；官方附件请用拉取或生成流程更新。
- TUI 的 `2/3` 处理星标、备注、分组和缓存入库，`2–4` 用 `p/m` 打开 PDF/MD。`4 附件` 面板有局部快捷键：`P/D` 拉 PDF/远端 Markdown，`M/U` 生成/恢复，`o` 只打开，`v` 用 Vim（Home Manager 默认），`n` 添加、`e` 替换用户附件（将文件复制到 `$PAPERLIT_DATA/attachments/<work_id>/import-*/`，打开和编辑的是副本，原件不改；`link --file` 和 `ingest` 仍按原路径登记）、`d` 后按 `y` 只解除关联并保留文件、`Enter` 打开或重建选中的缺失官方槽位；这些键在该面板优先于自定义命令，离开附件面板后保持原语义。

## 6. 输出契约

每个结论都要能追溯：

- 本地：`[LOCAL·curated]` / `[LOCAL·promoted]` / `[LOCAL·note]` + `work_id` + 路径。
- 远端：`[REMOTE·<source>]` + `id`，并说明“未入库”。
- 语义：带 `coverage`；如果 coverage 低于 100%，说明有 work 未被索引（例如 `low_quality`）。
- 没有结果就说没有；不要用一个相似标题冒充目标论文。
- 不要直接调用 `orx`；不要自动 promote；不要把 remote-cache 说成本地。

## 7. 示例决策

```text
“找 Seyb 2024 那篇”
  → find seyb24 --json                  → [LOCAL·curated] seyb2024mpm

“哪篇讲了 one-point scale independence？”
  → search "one-point scale independence" → Davis 2004

“用中文问 fractional Gaussian fields”
  → search "相关介质的分数高斯场"          → 命中 Guo 2019（注意 coverage/排名）

“本地有没有这篇：<某远端标题>？”
  → find ...（3）→ search ...（3）→ 明说本地没有
  → remote "..." --json                 → [REMOTE·alphaxiv] ...（未入库）

“把这篇远端论文收进本地库”
  → 用户明确要求后才 promote / curate

“先抓下来看看 PDF，不急着入库”
  → remote "..." --json              → 得到 alphaxiv:2610.40113
  → grab alphaxiv:2610.40113 --json  → /tmp/paperlit-grab/...（未入库）
```

## 8. 手动切换 PDF 正文版本与重新拉取

仅用户明确要求时执行 `regen-md <work_id> --json`（TUI `4` → `M`）或 `restore-md <work_id> --json`（`4` → `U`）。前者用已有 PDF 生成并切换新版；当前没有可用 PDF 时会自动先按 `fetch-pdf` 流程拉取 PDF 再生成。后者逐版恢复；两者都写入 catalog，不用于只读预览。原附件保留，用 `read <work_id> --path` 查当前路径。公式能排版不等于内容正确。切换不会自动重建语义索引，不擅自执行 reindex。用户明确要求重建 Markdown pull 时用 `fetch-md <work_id> --json`，只刷新远端报告，不新建文献、不拉取 PDF。

用户要求为已有文献补拉或重拉 PDF 且不新建文献时，执行 `fetch-pdf <work_id> [--force] [--no-browser] [--json]`（TUI 大写 `P`）。默认只处理缺 PDF 的文献；已有 PDF 必须经用户确认后再加 `--force` 或 TUI 按 `P` 后按 `y`。命令会复用共享真实 Chrome 适配器，在遇到 Cloudflare 人机验证或登录墙时弹出可见窗口等待用户手工完成；使用前要求 `chrome_path` 存在且可执行，未设置时失败并提示按 `5` 打开设置页（TUI 设置页可改 `chrome_path`、`browser_timeout`、`remote_source`、`grab_dir`、`allow_browser`）。不保存密码；真实 Chrome 使用限定来源/域名的独立 profile，CNKI 另用内置 Chromium 与限定域会话。没有图形环境（例如未配置 WSLg 的 WSL）会明确报错。全局设置与数据库分开：Home Manager 管理只读 `$XDG_CONFIG_HOME/paperlit/config.toml`，同目录 `settings.toml` 覆盖默认值，环境变量优先；TUI 和 `remote --default` 只写 `settings.toml`。失败原因记录在 `meta` 的 `pdf-status:<work_id>` 并显示在 TUI 详情，成功后清除。
