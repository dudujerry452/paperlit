import numpy as np
import onnxruntime as ort
from tokenizers import Tokenizer
from eval_embeddings import QUERIES, KEYS, PASSAGE_TEXTS, norm, rank_metrics

TOK = Tokenizer.from_file("models/ref/tokenizer.json")
TOK.enable_truncation(max_length=512)
TOK.enable_padding(pad_id=1, pad_token="<pad>")

def embed(path, texts):
    enc = TOK.encode_batch(texts)
    ids = np.array([e.ids for e in enc], dtype=np.int64)
    mask = np.array([e.attention_mask for e in enc], dtype=np.int64)
    types = np.array([e.type_ids for e in enc], dtype=np.int64)
    sess = ort.InferenceSession(path, providers=["CPUExecutionProvider"])
    out = sess.run(None, {"input_ids": ids, "attention_mask": mask, "token_type_ids": types})[0]
    m = mask[..., None].astype(np.float32)
    pooled = (out * m).sum(axis=1) / np.maximum(m.sum(axis=1), 1e-9)
    return norm(pooled.astype(np.float32))

qtexts = ["query: " + q for _, q, _ in QUERIES]
ptexts = ["passage: " + p for p in PASSAGE_TEXTS]
targets = [t for _, _, t in QUERIES]

fp = embed("models/ref/model.onnx", qtexts + ptexts)
qu = embed("models/ref/model_quantized.onnx", qtexts + ptexts)
for name, e in [("fp32", fp), ("quantized", qu)]:
    q, p = e[:len(qtexts)], e[len(qtexts):]
    rows, s = rank_metrics(q @ p.T, targets)
    print(name, s)
cos = np.sum(fp * qu, axis=1)
print("cos mean/min/max", float(cos.mean()), float(cos.min()), float(cos.max()))
