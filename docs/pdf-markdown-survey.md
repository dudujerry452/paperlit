# 论文 PDF → Markdown：原生文本与本地 OCR 选型（2026-12-20）

## 建议

1. 先修现有 MarkItDown 的 PDF 转换器：向 `extract_pages` 传 `LAParams(all_texts=True)`，递归遍历 `LTFigure`，遇到 `LTTextContainer` 取一次文字后停止向下遍历。只改参数或只改遍历都不够。仍需确保开发入口能找到打包好的 Python 依赖。保留 `## Page N`、原 PDF 和来源报告。
2. 对文字层异常的页，先尝试 Poppler `pdftotext -bbox-layout`；利用坐标重建段落、去页眉脚和检查串栏。它不是 Markdown 生成器。若以后要以速度为先，可评估将它提前到主路径，但需先满足现有 MarkItDown 契约、处理依赖分发和公式编码问题。
3. 仍无可用文字且页面确实有内容时才渲染该页做 OCR（光学字符识别）。英文低内存优先 Tesseract + `tessdata_fast/eng`，中英混排优先试 PP-OCRv6 Tiny + ONNX Runtime。先判断区域和阅读顺序；OCR 不应覆盖正常原文。OCR 属于提案，不是当前默认功能。
4. 需要高质量结构化 Markdown 时试 OpenDataLoader 本地模式；公式、复杂表格另走可选的高精度路径。保留页码、原图或裁剪坐标，不把乱码当成正确 LaTeX。不要默认上传文献。模型下载、缓存、版本和哈希应在部署阶段固定。

## 为什么不能只数文字

[LOCAL·promoted] `yuan2010srm`，`source=openalex`，`status=curated`，`origin=remote:openalex:10.3189/002214310792447770`，附件 `$PAPERLIT_DATA/remote/openalex/10.3189_002214310792447770.pdf`。10 页；同名 `.md` 是 `remote-report`，仅有题录和摘要。旧入库事件 `abstract_only=true, converted=null`，事件没保存异常原文。当前仓库入口直接用系统 `python3` 可复现缺 `magika`。以下为用依赖完整的 Python 另做的试验，不表示当时已生成全文。

- 旧转换器只遍历顶层。每页只剩出版商页脚，同一行重复 10 次。含页码标题共 901 个非空白字符，每页约 90 个，能通过 `src/convert.rs` 的总量 200、每页 80 门槛。递归提取约 4.54 万字符，10 页均有文字，无需 OCR。
- 字数够也会读错：`pdf_oxide` 的默认 Markdown 在左栏首句中插入右栏文字。首页检查 `preserve_layout=True` 和 `extract_page_text(..., 'column_aware')`，仍发生同样的错序。
- 质量检测应先排除元数据、页码标题、跨页重复的页边文字和控制字符，再统计有效正文、异常字符比例、缺文页分布。对纯图页、稀疏末页和封面单独判断，不仅凭一页字少就重做全篇。跨栏错序须另查坐标和连贯性。
- 建议用独立的转换状态和原因区分未尝试、失败、可疑、正常；可疑时 TUI 和命令行显示「md转换疑似失败」，JSON 保留失败原因、涉及页码、所用引擎。仅有摘要不是全文；成功导入或重转后重新评估，不能因新增一个 `.md` 文件直接清除警告。

## 本机小样本：原生 PDF

Intel Core Ultra 5 228V，Linux x86-64。另两篇为 [LOCAL·curated] `guo2019fgf`（13 页，`$PAPERLIT_DATA/library/pdf/guo19-fractional-gaussian-fields.pdf`）、[LOCAL·curated] `seyb2024mpm`（17 页，`$PAPERLIT_DATA/library/pdf/gptex/seyb24-unified-theory.pdf`），均为 `source=local,status=curated,origin=local`。数据目录默认 `~/.local/share/paperlit`。测试使用只读输入、独立临时输出、禁网进程；不写入 catalog。共 3 篇 40 页，不是通用排名。

每个文件新起进程，计入启动和输出，分文件取 3 次中位数再相加；pdfminer 仅各跑 1 次。内存为 GNU time `%M` 的最大值换算为 MiB，并非安装大小。各列时间单位为秒。纯文本和结构化 Markdown **不是等价任务**。

| 路径 | 雪论文 | Guo | Seyb | 合计 | 峰值 MiB | 本次观察 |
|---|---:|---:|---:|---:|---:|---|
| Poppler 25.10.0 `pdftotext` | 0.065 | 0.466 | 0.366 | 0.90 | 19 | 纯文本；首页两栏顺序正确，但页脚插在两栏之间 |
| [pdf_oxide 0.3.78](https://github.com/yfedoseev/pdf_oxide) Python 调 Rust | 0.416 | 0.768 | 0.818 | 2.00 | 112 | 逐页 `to_markdown`；有串栏、逐词加粗问题。MIT / Apache-2.0 |
| [OpenDataLoader PDF 2.7.0](https://github.com/opendataloader-project/opendataloader-pdf) | 2.074 | 4.136 | 3.379 | 9.59 | 559 | Java 21，本地非混合模式，Markdown；雪论文标题和双栏较好，仍把 2 和 2.1 合成一个标题。Apache-2.0 |
| pdfminer.six 递归提取 | 1.018 | 8.845 | 5.284 | 15.15 | 133 | 分页文本，不含 MarkItDown 初始化；不新增引擎，适合先解决漏字 |

`pdftotext -bbox-layout` 另测一次，三篇分别约 0.09、0.45、0.39 秒，不含后续 XML 解析和 Markdown 组装。直接解析三份 XML 均失败；移除不合法的控制字节（分别 88、35、8 个）后得到 10、13、17 页。雪论文首页页脚纵坐标 821，正文栏起点 378，按页边位置可识别夹进正文的页脚。清除非法字符不等于恢复了公式。

## 单页模拟扫描：OCR 成本

雪论文首页原图转为 1627×2300 PNG，无文字层。无网络、每次新起进程、3 次中位数、不含 PDF 渲染。单页清晰英文双栏，不代表中文、老扫描件、表格或公式表现。

| 路径 | 秒/页 | 峰值 MiB | 首页阅读顺序 |
|---|---:|---:|---|
| Tesseract 5.5.2，`tessdata_fast/eng`，单线程 | 5.03 | 87 | 正确 |
| PP-OCRv6 Tiny，[faster-paddle 1.0.4](https://github.com/cnmoro/faster-paddle)，1 线程 | 5.34 | 293 | 左栏正文跑到题名和摘要之前 |
| 同上，4 线程 | 2.29 | 395 | 同样错序 |

手工核对首页的 9 个短语顺序：题名、摘要、左栏 3 个位置、右栏 4 个位置。依次取 `stochastic reconstruction of the microstructure`、`three dimensional geometric descriptions`、`with high speed`、`numerical simulation has become`、`the microstructural parameters`、`characterized using statistical descriptors`、`the effective physical properties`、`the elastic moduli`、`on the other hand`，按小写英文字母分词比较。正常顺序为 `1 2 3 4 5 6 7 8 9`；pdf_oxide 默认 Markdown 为 `1 2 6 3 7 4 8 9 5`；faster-paddle 拼接文本为 `3 4 5 1 2 6 7 8 9`。这验证的是**流水线输出顺序**，不是把错序归因于字符识别模型。Tesseract fast 与 PP Tiny 都能找到全部 9 个短语。PP Small 在这套单线程配置下首次运行超过 20 秒，未继续计时。

## 公开资料和选型边界

- [Indra OCR](https://github.com/datalab-to/indra) 是近期高速 CPU 项目的可能候选。Tiny 权重小于 1 MB，仅拉丁印刷体 OCR，不含数学识别；默认版约 114 MB（含数学），多语种。还需要 NumPy、OpenCV、ONNX Runtime、PDFium 等。代码及 Tiny 权重 Apache-2.0，默认权重 Modified OpenRAIL-M。[官方 1.2.0 测试](https://github.com/datalab-to/indra/blob/main/docs/benchmarks.md)开启数学识别时为 4 核 3.77 页/秒、32 核 20.82 页/秒，指 300 页批处理吞吐，不是本机单页延迟。本次未实测该引擎。
- [PP-OCRv6 官方模型表](https://paddlepaddle.github.io/PaddleX/3.8/en/pipeline_usage/tutorials/ocr_pipelines/OCR.html)：Tiny 检测 1.9 MB、识别 4.4 MB；Small 为 9.6 + 20.4 MB。不能由权重大小推算进程内存。此次的第三方封装自带运行时与两套模型，压缩包约 43 MB。若改用项目已有的 ONNX Runtime，需要另测模型格式、预处理、布局排序和实际内存。
- [Tesseract fast](https://github.com/tesseract-ocr/tessdata_fast)：可按需只带所需语言，测试英文权重约 4 MiB。适合低频扫描页，不做数学公式结构恢复。[Fugu OCR](https://github.com/fugu-ai/fugu-ocr) 小模型约 4 MB，但主打财务文档；[LiteParse](https://github.com/run-llama/liteparse) 是 Rust + PDFium 的候选。二者未实测。
- [REMOTE·openalex] [OmniDocBench](https://doi.org/10.1109/CVPR52734.2025.02313)（未入库），[官方 v1.6_full 榜](https://github.com/opendatalab/OmniDocBench#end-to-end-evaluation)在调研时列出 Uzhi-OCR Luma 3.1（97.52）、Lingee-OCR（97.49）、PaddleOCR-VL-1.8（97.43）。总分综合文字、表格和数学公式，阅读顺序另列，不能当作原生双栏论文的轻量提取排名。0.9B 模型仅按每参数两字节已约 1.8 GB，尚未计算推理开销。这里不建议作为默认方案。

## 复测要点

在隔离临时目录中使用上述版本，令 `$PDF` 指向一篇输入；下列命令是核心参数，计时需分别启动进程。只对临时输出运行，不把候选文件直接写回文献库。

```bash
pdftotext "$PDF" - > native.txt
pdftotext -bbox-layout "$PDF" layout.xhtml
java -Xmx768m -jar opendataloader-pdf-cli.jar -q -f markdown --image-output off --markdown-page-separator 'PAGE%page-number%' -o . "$PDF"
pdftoppm -scale-to 2300 -singlefile -gray -png "$PDF" ocrpage
OMP_THREAD_LIMIT=1 tesseract ocrpage.png stdout --tessdata-dir "$FAST_MODELS" -l eng --psm 3
```

Python API：`PdfDocument(path).to_markdown(page_index)` 遍历每页；`OcrEngine(model_size='tiny', threads=4, det_max_side=1600).ocr(png_bytes)['text']`。OCR 结果按原样拼接输出评估，未做二次分栏。涉及的 PyPI wheel 按官方发布元数据核对 SHA-256 后临时解包，未安装到系统。
