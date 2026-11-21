import sys
from pathlib import Path

sys.path.insert(0, str(Path.home() / "llama-things/llama.cpp/gguf-py"))
import gguf

src = Path(sys.argv[1])
dst = Path(sys.argv[2])

reader = gguf.GGUFReader(str(src))
arch = reader.get_field(gguf.Keys.General.ARCHITECTURE).contents()
writer = gguf.GGUFWriter(str(dst), arch)

for field in reader.fields.values():
    if field.name == gguf.Keys.General.ARCHITECTURE or field.name.startswith("GGUF."):
        continue
    if field.name == "bert.attention.causal":
        continue
    val_type = field.types[0]
    sub_type = field.types[-1] if val_type == gguf.GGUFValueType.ARRAY else None
    writer.add_key_value(field.name, field.contents(), val_type, sub_type=sub_type)

writer.add_bool("bert.attention.causal", False)

for tensor in reader.tensors:
    writer.add_tensor(tensor.name, tensor.data, raw_dtype=tensor.tensor_type)

writer.write_header_to_file()
writer.write_kv_data_to_file()
writer.write_tensors_to_file()
writer.close()
print("wrote", dst, dst.stat().st_size)
