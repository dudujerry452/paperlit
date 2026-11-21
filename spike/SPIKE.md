# M2 Spike — 模型、llama.cpp、文档转换

- **日期**：2026-11-21
- **状态**：完成
- **目的**：验证 `multilingual-e5-small` 的 GGUF/llama.cpp 路径是否可用，并确定需求书中的待定项。
- **最终决定（同日更新）**：改用预构建 **ONNX fp16**；llama.cpp/GGUF 方案被放弃。见第 11 节。

---

## 1. 结论

1. **第三方 GGUF 不可靠**：测试了 3 个公开 GGUF，分别出现缺元数据、tokenizer 错误、ggml abort。最终改为**用当前 llama.cpp converter 自己转**。
2. **自转 Q8_0 与 ONNX fp32 参考几乎完全一致**：
   - top-1 / top-3 / MRR 完全相同；
   - cross-model cosine mean `0.9994`，min `0.9983`。
3. **llama.cpp 路径可用**：`llama-server --embedding --pooling mean` 输出 384 维，查询路径已验证。
4. **文档转换不再自造**：vendor 了 Microsoft MarkItDown v0.1.4；只对 PDF converter 做了一处本地 patch，让它输出 `## Page N` 页号。
5. **Nix 构建应做“源码 + 构建期下载/转换模型”**：不要依赖预编译二进制或第三方 GGUF。

---

## 2. 环境

| 组件 | 版本/来源 |
|---|---|
| llama.cpp | nixpkgs `llama-cpp-8069`；本地源码 commit `46847e6` (2026-10-04) |
| llama-server | 同上，`--embedding --pooling mean` |
| Python | 3.13.12（spike venv） |
| ONNX Runtime | 1.32.0 |
| PyTorch | 2.15.0+cpu |
| Transformers | 5.23.0 |
| sentencepiece | 0.2.3 |
| MarkItDown | vendored v0.1.4 |
| pdfminer.six | 20260107 |

---

## 3. 评测集

6 篇本地论文，6 个中文 query + 6 个英文 query：

- Guo 2019 — Fractional Gaussian Fields
- Davis 2004 — Photon Propagation in Heterogeneous Media
- Seyb 2024 — From Microfacets to Participating Media
- Cui 2026 — GPIS as Participating Media
- Xu 2025 — Practical GPIS with Sparse Convolutions
- Jensen 2001 — Practical Subsurface Light Transport

这是一个**故意偏难**的集合：六篇论文都在 GPIS / 参与介质附近，语义高度重叠。top-3 比 top-1 更有意义。

---

## 4. 结果

| 模型 | top-1 | top-3 | MRR |
|---|---:|---:|---:|
| ONNX fp32 参考 | 0.500 | 0.917 | 0.715 |
| 自转 GGUF Q8_0 (llama.cpp) | 0.500 | 0.917 | 0.715 |

Cross-model cosine（同一文本）：

- mean `0.9994`
- min `0.9983`
- max `0.9998`

逐条排名也完全一致。结论：**Q8_0 量化没有改变检索行为**。

### 为什么 top-1 只有 0.5

查询本身有歧义，且六篇文档高度相似。例如：

- “单点尺度无关性” 的参考排名是第 2；
- “微表面与参与介质的统一光传输理论” 的参考排名是第 4。

这不是模型坏，而是评测集难。真正要优化的是查询改写、chunk 粒度、rerank，不是换模型。

---

## 5. 被拒绝的第三方 GGUF

| 候选 | 结果 | 原因 |
|---|---|---|
| `cstr/multilingual-e5-small-GGUF` Q8_0 | 加载失败 | 缺 `bert.attention.causal`；补 key 后又出现 `token_types.weight` 形状不兼容 |
| `keisuke-miyako/...-q8_0` | 可加载，质量差 | tokenizer 是 `bert-bpe`；top-1 `0.167`，几乎全部被同一篇吸走 |
| `milimyname/...-Q8_0` | abort | 元数据看似正确，但 `ggml_compute_forward_add_non_quantized` 崩溃 |

结论：**不要在 Nix 构建里下载第三方 GGUF**。

---

## 6. 最终模型产物

- 源模型：`intfloat/multilingual-e5-small`
- HF revision：`614241f622f53c4eeff9890bdc4f31cfecc418b3`
- 转换器：`~/llama-things/llama.cpp/convert_hf_to_gguf.py`，commit `46847e6`
- 关键修正：把 `config.json` 的 `architectures` 设为 `["XLMRobertaModel"]`，让 converter 走 XLM-R SentencePiece 路径，而不是 BERT BPE 路径。

产物：

| 文件 | 大小 | SHA-256 |
|---|---:|---|
| `multilingual-e5-small-f16.gguf` | 232 MB | `1911d97a0f4bede2239b9cbe573f7e99bcfd79e87d66e00e5ce8cbd88ba0b6d5` |
| `multilingual-e5-small-q8_0-converted.gguf` | 127 MB | `45a09b60eacd4628e7b8e5a78f04dc90ccad044ed088b60790dd205e91b85a62` |

推荐发布 **Q8_0**：与 fp32 行为一致，体积约为 F16 的一半。

---

## 7. 文档转换

- 源码：Microsoft MarkItDown `v0.1.4`
- Tarball SHA-256：`fc3201f1cbc7438dff7861104cd3b6328ac298ee94e518ac844cb32192d2ef4b`
- Vendor 路径：`~/paperlit/vendor/markitdown/`
- License：MIT
- 本地修改：`PdfConverter` 改为逐页提取，输出 `## Page N` 标记。
- 测试：`guo19-fractional-gaussian-fields.pdf`
  - 65,391 字符
  - 13 个 `## Page N` 标记
  - 文本质量与系统 `markitdown` 一致

PDF 依赖：`pdfminer.six`（MarkItDown 的可选 `[pdf]` 依赖）。

---

## 8. 决策

| 项 | 决定 |
|---|---|
| 模型来源 | 构建期从 HF 固定 revision 转换；不使用第三方 GGUF |
| 量化 | Q8_0 |
| 推理 | llama.cpp；v1 用常驻 `llama-server` sidecar，已验证 |
| 文档转换 | vendored MarkItDown v0.1.4 + 本地 Page 标记 patch |
| PDF 依赖 | `pdfminer.six` |
| 页号 | MarkItDown 输出 `## Page N`；chunk 继承页码 |
| Nix | 从源码构建 Rust；构建期下载模型并转换/量化；模型进 store |
| 数据目录 | `$XDG_DATA_HOME/paperlit`（不污染 `~/papers` 的 git 仓库） |
| `work_id` | 首作者+年份+短标题，例如 `guo2019fgf`；冲突加 `-2`；创建后不可变 |
| chunk | 约 400 tokens，重叠 64，最大 500（模型上限 512） |
| 远端缓存 | 只缓存 `promote` 的条目；`remote` 查询不自动落盘 |
| 跨语言 | 中→英必须；其他语言 best-effort |
| `--include-remote` | v1 不做；远端必须显式 |

---

## 9. 复现命令（核心）

```sh
# 1. 下载 HF 源模型（固定 revision）
# config.json / model.safetensors / tokenizer / sentencepiece 等

# 2. 让 converter 走 XLM-R 路径
# config.json: architectures = ["XLMRobertaModel"]

# 3. 转 F16
PYTHONPATH=~/llama-things/llama.cpp/gguf-py \
  python ~/llama-things/llama.cpp/convert_hf_to_gguf.py \
  models/hf --outfile models/multilingual-e5-small-f16.gguf --outtype f16

# 4. 量化 Q8_0
llama-quantize models/multilingual-e5-small-f16.gguf \
  models/multilingual-e5-small-q8_0-converted.gguf Q8_0

# 5. 起 embedding server
llama-server -m models/multilingual-e5-small-q8_0-converted.gguf \
  --embedding --pooling mean --host 127.0.0.1 --port 18084 -c 512

# 6. 对比
GGUF_URL=http://127.0.0.1:18084/v1/embeddings \
  python eval_embeddings.py
```

---

## 10. 局限

- 评测集只有 6 篇、12 个 query；结论是“GGUF 与参考一致”，不是“语义搜索足够好”。
- v1 使用 `llama-server` sidecar；`llama-cpp-2` 进程内绑定尚未验证。
- Nix 构建期转换会引入 torch/transformers/sentencepiece 等 build 依赖，构建时间与 closure 会变大；这是“可复现”的代价。
- 第三方 GGUF 的失败说明：模型文件必须和 converter 版本一起 pin。


---

## 11. 最终决定：切到预构建 ONNX fp16

完成 GGUF 对比后，又测试了 Xenova 的预构建 ONNX 版本：

| 版本 | 大小 | top-1 | top-3 | MRR | 与 fp32 cosine |
|---|---:|---:|---:|---:|---:|
| fp32 ONNX | 449 MB | 0.500 | 0.917 | 0.715 | — |
| **fp16 ONNX** | **225 MB** | **0.500** | **0.917** | **0.715** | **1.0000** |
| quantized ONNX | 113 MB | 0.417 | 0.917 | 0.646 | 0.9963 |

fp16 与 fp32 的逐条排名完全相同；quantized 有明显下降。

Hash：

```text
model_fp16.onnx   0e0fe349c99ea21c6f3aa273af21f7fb753c1e1174ef1647032029c2be3251c3
tokenizer.json    0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39
```

决定：

- 模型：`Xenova/multilingual-e5-small` 的 `onnx/model_fp16.onnx` + `tokenizer.json`。
- 推理：ONNX Runtime。
- 放弃 llama.cpp、GGUF、torch/transformers、构建期模型转换。
- Nix 构建只需下载两个文件并校验 hash；构建时间显著下降。
- 需求书更新为 v0.6。
