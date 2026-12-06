"""Build the redistributable Windows companion ZIP from explicit source files."""

import argparse
import hashlib
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo


ROOT = Path(__file__).resolve().parents[1]
NAME = "md-audio-orca-speech-windows-x64.zip"
FILES = (
    "Install-Orca-Speech.cmd",
    "LICENSE",
    "requirements.txt",
    "assets/orca-speech.ico",
    "companion/README.md",
    "companion/__init__.py",
    "companion/app.py",
    "companion/selection.py",
    "companion/setup.py",
    "companion/speech.py",
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    output = parser.parse_args().output
    output.mkdir(parents=True, exist_ok=True)
    archive = output / NAME
    with ZipFile(archive, "w", compression=ZIP_DEFLATED) as bundle:
        for path in FILES:
            name = "START-HERE.md" if path == "companion/README.md" else path
            entry = ZipInfo(name, date_time=(2026, 12, 6, 0, 0, 0))
            source = ROOT / path
            data = source.read_bytes() if source.suffix == ".ico" else source.read_text(encoding="utf-8").encode("utf-8")
            if source.suffix == ".cmd":
                data = data.replace(b"\n", b"\r\n")
            bundle.writestr(entry, data, compress_type=ZIP_DEFLATED)
    with archive.open("rb") as stream:
        sha256 = hashlib.file_digest(stream, "sha256").hexdigest()
    (output / "orca-speech-SHA256SUMS.txt").write_text(f"{sha256}  {NAME}\n", encoding="ascii")
    print(archive)


if __name__ == "__main__":
    main()
