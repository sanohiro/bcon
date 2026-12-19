"""Run a Rust measurement inside a temporary copy of the terminal module."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def run_probe(test_name, sources):
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory)
        shutil.copytree(ROOT / "src", target / "src")
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy2(ROOT / name, target / name)
        for name, source in sources.items():
            with (target / "src/terminal" / name).open("a") as stream:
                stream.write(source)
        env = dict(os.environ, SHELL="/bin/sh")
        env.setdefault("CARGO_TARGET_DIR", str(ROOT / "target"))
        subprocess.run(
            ["cargo", "test", "--release", "--locked", "--manifest-path", target / "Cargo.toml",
             "--bin", "bcon", test_name, "--", "--nocapture"],
            check=True, env=env, cwd=ROOT,
        )
