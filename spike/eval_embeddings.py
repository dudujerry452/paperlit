import json, math, os, pathlib, urllib.request
import numpy as np
import onnxruntime as ort
from tokenizers import Tokenizer

BASE = pathlib.Path(__file__).resolve().parent
PASSAGES = json.loads((BASE / "out/passages.json").read_text())

# Clean the Seyb passage: the PDF injects author addresses/copyright into the abstract.
PASSAGES["seyb2024"]["passage"] = (
    "In this paper, we derive a theory of light transport on stochastic implicit surfaces, "
    "a geometry model capable of expressing deterministic geometry, microfacet surfaces, "
    "participating media, and an exciting new continuum in between containing aggregate "
    "appearance, non-classical media, and more. Our model naturally supports spatial "
    "correlations, missing from most existing stochastic models. Our theory paves the way "
    "for tractable rendering of scenes in which all geometry is described by the same "
    "stochastic model, while leaving ample future work for developing efficient sampling "
    "and rendering algorithms."
)

KEYS = list(PASSAGES.keys())
PASSAGE_TEXTS = [PASSAGES[k]["passage"] for k in KEYS]
QUERIES = [
    ("zh", "相关介质的分数高斯场", "guo2019"),
    ("zh", "单点尺度无关性", "davis2004"),
    ("zh", "微表面与参与介质的统一光传输理论", "seyb2024"),
    ("zh", "高斯过程隐式表面的无实现渲染", "cui2026"),
    ("zh", "稀疏卷积加速高斯过程隐式表面", "xu2025"),
    ("zh", "次表面散射的实用模型", "jensen2001"),
    ("en", "fractional Gaussian fields for spatially correlated media", "guo2019"),
    ("en", "one-point scale independence", "davis2004"),
    ("en", "unified theory of light transport with stochastic geometry", "seyb2024"),
    ("en", "realization-free rendering from level-crossing statistics", "cui2026"),
    ("en", "practical Gaussian process implicit surfaces with sparse convolutions", "xu2025"),
    ("en", "practical model for subsurface light transport", "jensen2001"),
]

def norm(x):
    return x / np.linalg.norm(x, axis=-1, keepdims=True)

def embed_onnx(texts):
    tok = Tokenizer.from_file(str(BASE / "models/ref/tokenizer.json"))
    tok.enable_truncation(max_length=512)
    tok.enable_padding(pad_id=1, pad_token="<pad>")
    enc = tok.encode_batch(texts)
    ids = np.array([e.ids for e in enc], dtype=np.int64)
    mask = np.array([e.attention_mask for e in enc], dtype=np.int64)
    types = np.array([e.type_ids for e in enc], dtype=np.int64)
    sess = ort.InferenceSession(str(BASE / "models/ref/model.onnx"), providers=["CPUExecutionProvider"])
    out = sess.run(None, {"input_ids": ids, "attention_mask": mask, "token_type_ids": types})[0]
    m = mask[..., None].astype(np.float32)
    pooled = (out * m).sum(axis=1) / np.maximum(m.sum(axis=1), 1e-9)
    return norm(pooled.astype(np.float32))

def embed_gguf(texts, url=None):
    url = url or os.environ.get("GGUF_URL", "http://127.0.0.1:18081/v1/embeddings")
    vecs = []
    for t in texts:
        req = urllib.request.Request(
            url,
            data=json.dumps({"input": [t], "model": "e5"}).encode(),
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(req, timeout=60) as r:
            d = json.load(r)
        vecs.append(d["data"][0]["embedding"])
    return norm(np.array(vecs, dtype=np.float32))

def rank_metrics(sims, targets):
    rows = []
    for i, target in enumerate(targets):
        order = np.argsort(-sims[i])
        rank = int(np.where(order == KEYS.index(target))[0][0]) + 1
        rows.append({
            "rank": rank,
            "top1": KEYS[order[0]],
            "top3": [KEYS[j] for j in order[:3]],
            "score": float(sims[i, KEYS.index(target)]),
        })
    top1 = sum(r["rank"] == 1 for r in rows) / len(rows)
    top3 = sum(r["rank"] <= 3 for r in rows) / len(rows)
    mrr = sum(1.0 / r["rank"] for r in rows) / len(rows)
    return rows, {"top1": top1, "top3": top3, "mrr": mrr}

def main():
    qtexts = [("query: " + q) for _, q, _ in QUERIES]
    ptexts = [("passage: " + p) for p in PASSAGE_TEXTS]
    targets = [t for _, _, t in QUERIES]

    print("embedding reference (ONNX fp32)...")
    ref = embed_onnx(qtexts + ptexts)
    ref_q, ref_p = ref[: len(qtexts)], ref[len(qtexts):]
    print("embedding GGUF (llama.cpp Q8_0)...")
    gg = embed_gguf(qtexts + ptexts)
    gg_q, gg_p = gg[: len(qtexts)], gg[len(qtexts):]

    ref_sims = ref_q @ ref_p.T
    gg_sims = gg_q @ gg_p.T
    ref_rows, ref_sum = rank_metrics(ref_sims, targets)
    gg_rows, gg_sum = rank_metrics(gg_sims, targets)
    cos_same = np.sum(ref * gg, axis=1)

    result = {
        "keys": KEYS,
        "queries": [{"lang": l, "query": q, "target": t} for l, q, t in QUERIES],
        "reference": {"metrics": ref_sum, "rows": ref_rows},
        "gguf": {"metrics": gg_sum, "rows": gg_rows},
        "cross_model_cosine": {
            "mean": float(cos_same.mean()),
            "min": float(cos_same.min()),
            "max": float(cos_same.max()),
        },
    }
    (BASE / "out/eval.json").write_text(json.dumps(result, ensure_ascii=False, indent=2))

    lines = ["# Embedding spike", "", "## Metrics", "",
             "| model | top-1 | top-3 | MRR |", "|---|---:|---:|---:|",
             f"| ONNX fp32 reference | {ref_sum['top1']:.3f} | {ref_sum['top3']:.3f} | {ref_sum['mrr']:.3f} |",
             f"| GGUF Q8_0 (llama.cpp) | {gg_sum['top1']:.3f} | {gg_sum['top3']:.3f} | {gg_sum['mrr']:.3f} |",
             "", f"Cross-model cosine: mean {cos_same.mean():.4f}, min {cos_same.min():.4f}, max {cos_same.max():.4f}", "",
             "## Per query", "",
             "| lang | query | target | ref rank | gguf rank | gguf top-1 |",
             "|---|---|---|---:|---:|---|"]
    for (lang, q, t), rr, gr in zip(QUERIES, ref_rows, gg_rows):
        lines.append(f"| {lang} | {q} | {t} | {rr['rank']} | {gr['rank']} | {gr['top1']} |")
    (BASE / "out/REPORT.md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))

if __name__ == "__main__":
    main()
