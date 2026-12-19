# 知网接入与验证

## 字段和版本

SQLite v3 保留原 `works.origin`，不改变 curated、remote-cache 或分组语义。不要让 v2 二进制向已经升级的库写数据。切换正式库前先备份 catalog 和附件并更新所有写入端。只读旧库不会触发升级；新版 `init`、入库或分组等走迁移的写操作会在事务内添加字段。迁移只使用现有 origin，不发网络请求。

| 数据库 | 含义 |
| --- | --- |
| source / source_id | 本地为 local / NULL；远端从 remote:提供方:编号 分离，编号中的冒号原样保留 |
| source_url | 可公开的详情链接，旧记录没有保存的链接不回填 |
| venue / abstract / authors | 原有期刊、摘要和有序作者表；入库时保存 |
| keywords | JSON 字符串数组，缺省为空数组 |
| volume / issue / pages | 字符串；pages 是期刊印刷页码，不是 PDF 文件页数 |

查询端的 source 从笼统的 remote 细化为具体来源，如 openalex、alphaxiv、cnki。判断是否本地精选请检查 status；判断是否曾从远端入库请检查 origin。仅检索列表不一定有全部字段；详情与 PDF 可补充缺失值，不以出版月份代替期号。部分网络首发稿从 PDF 页眉页脚提取期次；仅当首尾页码差加一与实际页数相同时补充连续页码。

## 验证（2026-12-20）

开发分支 `feat/cnki-adapter`。以下使用仓库构建的二进制，数据目录隔离。未修改个人 catalog，未把论文或浏览器会话加入 Git。

`nix develop .#cnki`

提供 CNKI 专用 Python 和 Playwright Chromium。以下命令在此环境中运行。

`cargo test --locked --offline`

60 项通过。包含临时 v2 库只读及迁移、模拟检索、抓取、显式入库和来源回查。入库测试用模拟文献，不操作用户库。

`"$PAPERLIT_CNKI_PYTHON" -B tests/cnki_browser.py -v`

4 项离线检查通过：期刊页解析、临时链接隔离、官网匹配、浏览器等待与恢复。

`target/debug/paperlit remote --source cnki '系统思维下未成年人审判实践法学研究的理论分析与实践展开' --limit 3 --json`

主站实测弹窗，用户手动验证后无需回车，退出码 0，返回 1 条同名结果。后续打开主站临时链接时 HTTP 403；独立会话检索也遇到 403。保存会话不能保证下次免验证，机构下载没有实测通过。不要将其解释为用户未订阅。

`target/debug/paperlit remote 'https://flsy.cbpt.cnki.net/portal/journal/portal/client/paper/13f747e4f842b9f01600e2a6ad2a1252' --json`

[REMOTE·cnki] cnki:flsy.13f747e4f842b9f01600e2a6ad2a1252，未入库。期刊《法律适用》，姜丹、孙鹏庆、王海彤，2026-12-08，5 个关键词及摘要。页面未给出 DOI 和卷号。

`target/debug/paperlit grab cnki:flsy.13f747e4f842b9f01600e2a6ad2a1252 --json`

在 `/tmp/paperlit-grab/cnki/flsy.13f747e4f842b9f01600e2a6ad2a1252/` 生成 report.md、paper.pdf 和 paper.md。18 页，2026 年第 12 期，161–178 页。来源是公开期刊官网，不是主站的机构下载。

`sha256sum /tmp/paperlit-grab/cnki/flsy.13f747e4f842b9f01600e2a6ad2a1252/paper.pdf`

`c7df8bb152b56e069214dbb9447f6cbc30173b7b877d200683b49f340721d9c2`，与此前单独获取的期刊 PDF 相同。
