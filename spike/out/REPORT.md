# Embedding spike

## Metrics

| model | top-1 | top-3 | MRR |
|---|---:|---:|---:|
| ONNX fp32 reference | 0.500 | 0.917 | 0.715 |
| GGUF Q8_0 (llama.cpp) | 0.500 | 0.917 | 0.715 |

Cross-model cosine: mean 0.9994, min 0.9983, max 0.9998

## Per query

| lang | query | target | ref rank | gguf rank | gguf top-1 |
|---|---|---|---:|---:|---|
| zh | 相关介质的分数高斯场 | guo2019 | 1 | 1 | guo2019 |
| zh | 单点尺度无关性 | davis2004 | 2 | 2 | guo2019 |
| zh | 微表面与参与介质的统一光传输理论 | seyb2024 | 4 | 4 | guo2019 |
| zh | 高斯过程隐式表面的无实现渲染 | cui2026 | 3 | 3 | xu2025 |
| zh | 稀疏卷积加速高斯过程隐式表面 | xu2025 | 2 | 2 | guo2019 |
| zh | 次表面散射的实用模型 | jensen2001 | 2 | 2 | guo2019 |
| en | fractional Gaussian fields for spatially correlated media | guo2019 | 1 | 1 | guo2019 |
| en | one-point scale independence | davis2004 | 1 | 1 | davis2004 |
| en | unified theory of light transport with stochastic geometry | seyb2024 | 1 | 1 | seyb2024 |
| en | realization-free rendering from level-crossing statistics | cui2026 | 2 | 2 | xu2025 |
| en | practical Gaussian process implicit surfaces with sparse convolutions | xu2025 | 1 | 1 | xu2025 |
| en | practical model for subsurface light transport | jensen2001 | 1 | 1 | jensen2001 |
