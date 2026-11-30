#!/usr/bin/env python3
"""生成 Flatpak 构建所需的 cargo-sources.json（vendored crates 下载清单）。

用法：
    python3 scripts/flatpak/generate-cargo-sources.py > scripts/flatpak/cargo-sources.json

原理：读取 Cargo.lock，对每个 crates.io 依赖输出其下载 URL 与 SHA256。
这是 https://github.com/flatpak/flatpak-builder-tools/blob/master/cargo/flatpak-cargo-generator.py
的极简内联版（避免额外 pip 依赖；仅支持 crates.io 源，与本项目依赖一致）。
"""

import json
import hashlib
import sys
from pathlib import Path
from urllib.request import urlopen

LOCK = Path(__file__).resolve().parent.parent.parent / "Cargo.lock"


def main() -> int:
    lock = json.loads(LOCK.read_text())
    sources = []
    for pkg in lock["package"]:
        name = pkg["name"]
        version = pkg["version"]
        sha = pkg.get("checksum", "")
        source = pkg.get("source", "")
        if not source.startswith("registry+https://github.com/rust-lang/crates.io-index"):
            # path / git 依赖由 type: dir 源自带覆盖，跳过
            continue
        crate_url = (
            f"https://static.crates.io/crates/{name}/{name}-{version}.crate"
        )
        # 校验缺失 checksum 时现场下载计算（Cargo.lock 一般都有）
        if not sha:
            data = urlopen(crate_url).read()
            sha = hashlib.sha256(data).hexdigest()
        sources.append(
            {
                "type": "file",
                "url": crate_url,
                "sha256": sha,
                "dest": "cargo/vendor",
                "dest-filename": f"{name}-{version}.crate",
            }
        )

    # cargo 配置：指向 vendor 目录（离线构建）
    config = {
        "type": "file",
        "url": "data:application/json;charset=utf-8,"
        + json.dumps(
            {
                "source": {
                    "crates-io": {"replace-with": "vendored-sources"},
                    "vendored-sources": {"directory": "cargo/vendor"},
                }
            },
            separators=(",", ":"),
        ).replace(":", "%3A"),
        "dest": ".cargo/",
        "dest-filename": "config",
    }
    sources.append(config)
    json.dump(sources, sys.stdout, indent=2)
    print()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
