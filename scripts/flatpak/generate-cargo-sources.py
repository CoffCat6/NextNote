#!/usr/bin/env python3
"""生成 Flatpak 构建所需的 cargo-sources.json（vendored crates 下载清单）。

用法：
    python3 scripts/flatpak/generate-cargo-sources.py > scripts/flatpak/cargo-sources.json

原理：读取 Cargo.lock（TOML），对每个 crates.io 依赖输出 archive 源与
.cargo-checksum.json，并写入 cargo 离线配置（指向 cargo/vendor）。
输出格式与官方 flatpak-cargo-generator.py 一致（archive + inline + 配置）。
"""

import json
import sys
import tomllib
from pathlib import Path

LOCK = Path(__file__).resolve().parent.parent.parent / "Cargo.lock"
CRATES_IO = "https://static.crates.io/crates"
VENDOR_DIR = "cargo/vendor"


def main() -> int:
    lock = tomllib.loads(LOCK.read_text())
    sources: list[dict] = []
    registry = 0
    for pkg in lock.get("package", []):
        name = pkg["name"]
        version = pkg["version"]
        source = pkg.get("source", "")
        # path / git 依赖（workspace crate、vendor/xattr）由 manifest 的
        # dir 源带入仓库，无需 crates.io 下载。
        if not source.startswith("registry+https://github.com/rust-lang/crates.io-index"):
            continue
        checksum = pkg.get("checksum")
        if not checksum:
            print(
                f"missing checksum for {name} {version}",
                file=sys.stderr,
            )
            return 1
        registry += 1
        crate_url = f"{CRATES_IO}/{name}/{name}-{version}.crate"
        dest = f"{VENDOR_DIR}/{name}-{version}"
        sources.append(
            {
                "type": "archive",
                "archive-type": "tar-gzip",
                "url": crate_url,
                "sha256": checksum,
                "dest": dest,
            }
        )
        sources.append(
            {
                "type": "inline",
                "contents": json.dumps({"package": checksum, "files": {}}),
                "dest": dest,
                "dest-filename": ".cargo-checksum.json",
            }
        )
    # cargo 离线配置：CARGO_HOME 是 /run/build/nextnote/cargo（见 manifest env）
    config = (
        "[source.crates-io]\n"
        "replace-with = \"vendored-sources\"\n\n"
        "[source.vendored-sources]\n"
        f"directory = \"{VENDOR_DIR}\"\n"
    )
    sources.append(
        {
            "type": "inline",
            "contents": config,
            "dest": "cargo",
            "dest-filename": "config",
        }
    )
    json.dump(sources, sys.stdout, indent=2)
    print()
    print(f"generated {len(sources)} sources ({registry} crates)", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
