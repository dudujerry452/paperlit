# 并行检索与来源实测（2026-12-20，本机）

分支 `feat/parallel-remote`。以下为当次网络与样本的观测，并非长期可用性承诺。使用临时 XDG 配置、临时数据和抓取目录，未向个人 catalog 写入文献。下列命令用仓库构建版，涉及知网时启用 `nix develop .#cnki`。

## 检索

`target/debug/paperlit remote 'graph neural networks' --source all --limit 8 --json`

返回码 0，合并结果 8 条。按来源列出的是截断前的候选数；耗时含请求与解析，不是首字节延迟。

| 搜索策略 | 本次结果 | 耗时 |
| --- | --- | ---: |
| keyword（alphaXiv） | 8 条 | 3.09 s |
| openalex | 8 条 | 3.31 s |
| biorxiv（通过 OpenAlex 限定来源） | 8 条 | 3.12 s |
| pubmed | 8 条 | 5.21 s |
| cnki（主站） | HTTP 403，不能判断是否有匹配结果 | 4.29 s |

`target/debug/paperlit remote 'graph neural networks' --source embedding --limit 8 --json`

alphaXiv 语义检索返回 8 条。all 不重复查询这条策略。

`target/debug/paperlit remote --default openalex,pubmed`

在临时配置写入 remote_source；未改用户的默认配置。

`target/debug/paperlit remote 'Graph neural networks in histopathology' --limit 10 --json`

OpenAlex 和 PubMed 各返回 10 条候选，合并后保留 10 条，其中两条有多个来源编号。一条例子是 [REMOTE·openalex] openalex:10.1016/j.media.2024.103444 和 [REMOTE·pubmed] pubmed:39793218（均未入库）。两次独立抓取的 PDF 都有 23 页，SHA-256 都是 `8a2c4680f61a894421d3588f9c17644dd7f12576a4eb20875d2e196678292cd1`。

## 详情与全文

一篇样本没有 PDF，不能推出整个数据库没有全文；grab 成功也可能只有题录。检查返回的 pdf、md、abstract_only 和警告。以下均为远端样本、未入库。

`target/debug/paperlit grab alphaxiv:1812.08434 --json`

[REMOTE·alphaxiv] 26 页 PDF 和 Markdown。原解析器误用报告正文作标题；增加 Detailed Report 标题识别后，重新查询详情得到 Graph Neural Networks: A Review of Methods and Applications。

`target/debug/paperlit grab biorxiv:10.1101/2022.10.21.513175 --json`

[REMOTE·biorxiv] 8 页 PDF 和 Markdown。

`target/debug/paperlit grab openalex:10.1038/s43586-024-00294-7 --json`

[REMOTE·openalex] 只有题录报告，此记录没有解析出开放 PDF。

`target/debug/paperlit grab openalex:10.1016/j.media.2024.103444 --json`

[REMOTE·openalex] 23 页 PDF 和 Markdown。

`target/debug/paperlit grab pubmed:39793218 --json`

[REMOTE·pubmed] 23 页 PDF 和 Markdown；通过 DOI 在 OpenAlex 找到全文。

`target/debug/paperlit grab cnki:flsy.13f747e4f842b9f01600e2a6ad2a1252 --json`

[REMOTE·cnki] 期刊官网详情可查，复用先前已下载的 18 页 PDF 与 Markdown。本次没有重新下载知网全文；这不代表知网主站机构入口通过。见[知网实测与 403 分析](cnki.md)。

## 离线验证

`cargo test --locked --offline`

66 项 Rust 测试通过。并发测试使用回环服务器：两次连接全部到达前不返回任何响应。另有部分失败、全失败、全空、结果顺序、去重、编号直达与临时配置回归测试。

`python3 tests/tui_smoke.py`

Release 终端测试通过。隔离配置下保存两个来源，检查实际终端内的并行检索、合并结果、Tab 切换和临时抓取。

## 每源时限与取消

`target/debug/paperlit remote --source all 'Stochastic reconstruction of the microstructure of equilibrium form snow and computation of effective elastic properties' --limit 30 --json`

使用已安装版的知网 Python 和浏览器、独立缓存。前四源用时 1.6–2.5 秒；知网触发人工验证，14.5 秒时报告结果表解析失败，并非超时。[REMOTE·openalex] `10.3189/002214310792447770` 排合并结果第 2，单查 OpenAlex 第 1，未入库。旧逻辑等待每个来源结束，且验证循环没有截止时间。原来的 Esc 只丢弃接收端。

`python3 tests/remote_timeout.py`

用本地服务器和模拟知网进程并发测试。普通来源约 15 秒断开连接，知网约 30 秒停止并清理子进程；单源失败退出 5，all 在约 30 秒返回其他来源命中，退出 0。

`python3 tests/tui_smoke.py`

在隔离的 tmux 会话检查 Esc 后两个挂起连接均关闭、知网模拟子进程退出、可立即再搜。模拟 xdg-open 检查三个标准流、父进程和会话，并确认退出 paperlit 后仍在运行。
