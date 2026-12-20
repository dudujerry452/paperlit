"""Optional integration: compare the installed dev binary with pdf-test's five-paper runs."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile

BIN = Path(__file__).resolve().parents[1] / "bin/paperlit"


def run(root, reference, snow):
    env = dict(os.environ, PAPERLIT_DATA=str(root), XDG_CONFIG_HOME=str(root))
    for key in ("PAPERLIT_ROOT", "PAPERLIT_PDF2MD"):
        env.pop(key, None)

    def cli(*args):
        return subprocess.check_output([BIN, *args], env=env, timeout=50, text=True).strip()

    cli("init")
    samples = json.loads((reference / "five.json").read_text())
    if snow:
        samples.append(dict(key="snow", pages=10))
    for sample in samples:
        key = sample["key"]
        pdf = root / (key + ".pdf")
        shutil.copyfile(snow if key == "snow" else reference / f"samples/five/{key}.pdf", pdf)
        original = root / (key + ".md")
        original.write_text("unchanged original" * 6000)
        with sqlite3.connect(root / "catalog.db") as db:
            db.execute("INSERT INTO works(work_id,kind,title,created_at,updated_at) VALUES(?,'paper',?,1,1)", (key,key))
            for path, role in [(original, "remote-report" if key == "snow" else "md"), (pdf,"pdf")]:
                digest = hashlib.sha256(path.read_bytes()).hexdigest()
                db.execute("INSERT INTO files(file_id,work_id,role,path,sha256,bytes,added_at) VALUES(?,?,?,?,?,?,1)",
                           (key+role,key,role,str(path),digest,path.stat().st_size))
        new = Path(json.loads(cli("regen-md",key,"--json"))["current"])
        assert cli("read",key,"--path") == str(new)
        body = new.read_text()
        assert len(re.findall(r"^## Page \d+$",body,re.M)) == sample["pages"]
        figures = re.findall(r"!\[Figure \d+\]\(([^)]+)\)",body)
        assert all((new.parent / name).is_file() for name in figures)
        formulas = re.findall(r"^\$\$\n(.*?)\n\$\$$",body,re.S|re.M)
        if key == "snow":
            assert len(body)>30000 and "## 5. CONCLUSIONS" in body and "## REFERENCES" in body
            assert "With high-speed large-capacity supercomputing facilities, numerical simulation" in body
            assert body.index("With high-speed") < body.index("characterized using statistical descriptors")
        else:
            audit = json.loads((reference / f"runs/five/{key}/native-all.audit.json").read_text())
            assert formulas == [item["latex"] for item in audit]
            if key == "attention":
                assert len(figures) >= 2
        cli("restore-md",key)
        assert cli("read",key,"--path") == str(original)
        assert original.read_text() == "unchanged original" * 6000 and new.is_file()
        print(key, sample["pages"], len(body), len(formulas), len(figures), "OK", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(tmp), Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv)>2 else None)
