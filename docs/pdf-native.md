# PDF 原生转换与版本切换

本分支把 pdf-test 的原生路径移到 scripts/pdf_native/，不依赖实验仓库运行。无文字层不做 OCR。需要 PDF 转换时，导入、本地缓存和临时抓取共用 scripts/pdf2md.py；已有全文按原规则复用，只有手动重生成会主动转换已有 PDF。

## 本机运行

从仓库根目录执行。bin/paperlit 优先使用 target/release/paperlit，宿主安装版不会自动更新。

`test -d target/pdf-deps || python3 scripts/setup-pdf.py` → Linux x86-64 上准备固定版本的 PDFium Python 包和 KaTeX，首次需要联网。转换本身不联网。本机复用了实验已校验的同版本缓存，未安装系统包。

`cargo build --release --offline --locked` → 已有 Cargo 缓存时生成 target/release/paperlit。

`bin/paperlit tui` → 选本地或持久缓存中的论文；M 根据 PDF 重生成，完成后 m 打开新版。U 恢复上版，m 打开恢复后的文档。操作期间可以浏览其他行。

`bin/paperlit regen-md --help` → 显示 regen-md [OPTIONS] <WORK_ID>，支持 --json。

`bin/paperlit restore-md --help` → 显示 restore-md [OPTIONS] <WORK_ID>，支持 --json。

以下命令会修改指定库，仅在明确要试用该文献时执行。恢复不是删除：新版和插图仍留在磁盘。

`bin/paperlit regen-md "$ID" --json` → 生成独立目录和正文，输出 previous、current、can_restore。

`bin/paperlit read "$ID" --path` → 新生成版本是当前文档时只输出其路径；原始附件用 get --md 查看。

`bin/paperlit restore-md "$ID" --json` → 回退一次；原来只有报告时返回报告路径，原来没有 MD 或报告时 current 为 null。历史耗尽再执行会报错。

## 版本和失败边界

- 提取前读取附件快照，不在转换期间持有写锁。正文去除页标记、图链、核对提示，三页起重复行只计一次；总计少于 200 个非空白字符或平均每页少于 80 个字符时不切换。多份内容不同的 PDF 不猜测主件。
- 版本目录在数据目录 text/versions/ 下。旧 PDF、原始 MD、报告和笔记均不覆盖。schema 3 的 meta 中用 md-history:<work_id> 存原始路径与新版路径栈；files 只额外挂当前生成版，text_quality 为 regenerated。原始附件仍在 files。切换事务同时记录事件、更新当前附件、作废旧 MD 的语义片段。事务失败不切换；不自动重建索引。
- 若用户在外部编辑旧路径下的文件，恢复读取的是该路径当前的内容，不是字节快照。没有删除历史文件和自动清理功能。操作失败时只清理本次新建的临时目录。
- 分栏、图注和公式是启发式推断。语法检查失败的公式保留缩进源码并提示，图像只用于普通插图。无 KaTeX 或 Node 时只作基础语法检查。不能把语法正确或正文够长当作数学正确。

## 隔离测试

`cargo test --locked --offline` → 35 项库测试、28 项 CLI 测试、4 项 skill 测试和 1 项旧库迁移测试通过。包含两次生成和逐次恢复、上版缺失、短正文、转换报错、重复页脚与索引失效。

`cargo clippy --offline --locked --lib -- -D warnings -A clippy::manual-is-multiple-of` → 通过；跳过已有的取模风格告警。

`python3 tests/tui_smoke.py` → 独立 tmux 会话在临时库执行 M、m、U、m，核对打开器收到的两个实际路径。

`python3 tests/pdf_native.py ../pdf-test "$HOME/.local/share/paperlit/remote/openalex/10.3189_002214310792447770.pdf"` → 只读原 PDF，把副本放进临时库。五篇 58 页的 109 段 LaTeX 与实验输出逐段相同；雪论文另 10 页，恢复出标题、引言、结论和参考文献，检查了首页左右栏顺序。六篇均验证插图链接和恢复后的原路径。雪论文只定位到 1 段独立数学块，不代表其公式完整。

五篇回归输入见 pdf-test/five.json：[LOCAL·curated] guo2019fgf、seyb2024mpm；[REMOTE·alphaxiv] 1706.03762、2506.11101 和 [REMOTE·openalex] 10.16452/j.cnki.sdkjsk.2025.02.008 仅为临时实验样本，未入正式库。雪论文 [LOCAL·promoted] yuan2010srm 使用原 PDF 的只读副本。测试不改主库。
