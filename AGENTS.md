# paperlit project rules

本项目的 agent 必须遵守 `REQUIREMENTS.md` 与 `.pi/skills/paperlit/SKILL.md`。

- 任何文献问题先查本地：`bin/paperlit find ...`，概念问题用 `nix develop --command bin/paperlit search ...`。
- 读 Markdown 用 `bin/paperlit read "<query>" --path`（agent 热路径）；直接看内容用 `bin/paperlit read "<query>"`。
- 本地明确没有，才允许 `bin/paperlit remote ...`；远端结果必须标 `[REMOTE·<source>]`。
- `bin/paperlit grab <source:id>` 只把远端 PDF/Markdown 抓到 `$PAPERLIT_GRAB_DIR`（默认 `/tmp/paperlit-grab`），是临时文件，**不是入库**；不得标 `[LOCAL]`。
- 分组（`paperlit group ...`）只是组织层：不改 `status`/`origin`，不影响检索结果。
- 禁止直接调用 `orx discover` / `orx paper`；`paperlit remote`、`grab` 原生请求各来源，不需要安装 orx。
- 禁止自动 `promote` / `curate` / `ingest` / `reindex`；只有用户明确要求才执行。
- 保留 `source`、`status`、`origin`、`coverage`、本地路径；不得把 remote-cache 说成本地。
- 不要修改 `~/papers`；不要删除 `spike/` 证据。
