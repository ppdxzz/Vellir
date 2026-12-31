"""从 Cargo.lock 与本地 Cargo 缓存生成或校验 THIRD-PARTY-NOTICES.txt。"""

from __future__ import annotations

import argparse
import ast
import os
import re
import tarfile
from pathlib import Path

try:
    import tomllib  # Python 3.11+
except ModuleNotFoundError:
    tomllib = None

ROOT = Path(__file__).resolve().parents[2]
LOCK_PATH = ROOT / "Cargo.lock"
OUTPUT_PATH = ROOT / "THIRD-PARTY-NOTICES.txt"

NOTICE_RE = re.compile(r"^(notice|third[-_]?party|legal)", re.IGNORECASE)
LICENSE_RE = re.compile(r"^(licen[cs]e|copying|unlicense|copyright)", re.IGNORECASE)
COPYLEFT_RE = re.compile(r"\b(AGPL|GPL|LGPL|MPL|CDDL|EUPL)\b", re.IGNORECASE)
PERMISSIVE_RE = re.compile(
    r"\b(MIT|Apache-2\.0|BSD-2-Clause|BSD-3-Clause|ISC|Zlib|0BSD|Unlicense|Unicode-3\.0|BSL-1\.0)\b"
)
# 仅递归扫描 src/ 下内嵌的独立许可文件（例如 tracing-core/src/spin/LICENSE），跳过源码文件。
SOURCE_CODE_EXTS = {".rs", ".c", ".h", ".cpp", ".hpp", ".m", ".mm", ".s", ".asm", ".py", ".sh", ".js", ".ts"}


def cargo_home() -> Path:
    env = os.environ.get("CARGO_HOME")
    return Path(env) if env else Path.home() / ".cargo"


def normalize_text(raw: bytes) -> str:
    text = raw.decode("utf-8", errors="replace")
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    lines = [line.rstrip() for line in text.split("\n")]
    return "\n".join(lines).strip()


def _unescape_toml_string(token: str) -> str:
    token = token.strip()
    if token.startswith("'") and token.endswith("'"):
        return token[1:-1]
    if token.startswith('"') and token.endswith('"'):
        return ast.literal_eval(token)
    return token


def _strip_toml_comments(text: str) -> str:
    out: list[str] = []
    in_quote: str | None = None
    escaped = False
    i = 0
    while i < len(text):
        ch = text[i]
        if in_quote:
            out.append(ch)
            if in_quote == '"' and not escaped and ch == "\\":
                escaped = True
            else:
                if not escaped and ch == in_quote:
                    in_quote = None
                escaped = False
        else:
            if ch in ('"', "'"):
                in_quote = ch
                out.append(ch)
            elif ch == "#":
                while i < len(text) and text[i] != "\n":
                    i += 1
                continue
            else:
                out.append(ch)
        i += 1
    return "".join(out)


def _extract_toml_array(section: str, key: str) -> list[str] | None:
    m = re.search(rf"^{re.escape(key)}\s*=\s*\[", section, re.MULTILINE)
    if not m:
        return None
    i = m.end()
    in_quote: str | None = None
    escaped = False
    buf: list[str] = []
    while i < len(section):
        ch = section[i]
        if in_quote:
            buf.append(ch)
            if in_quote == '"' and not escaped and ch == "\\":
                escaped = True
            else:
                if not escaped and ch == in_quote:
                    in_quote = None
                escaped = False
        else:
            if ch in ('"', "'"):
                in_quote = ch
                buf.append(ch)
            elif ch == "#":
                while i < len(section) and section[i] != "\n":
                    i += 1
                continue
            elif ch == "]":
                break
            else:
                buf.append(ch)
        i += 1
    raw_items = re.findall(r'"(?:\\.|[^"\\])*"|\'[^\']*\'', "".join(buf))
    return [_unescape_toml_string(item) for item in raw_items]


def _parse_package_section_fallback(raw: bytes) -> dict:
    text = raw.decode("utf-8", errors="replace").replace("\r\n", "\n")
    in_package = False
    multiline_delim: str | None = None
    pkg_lines: list[str] = []

    for line in text.split("\n"):
        stripped = line.strip()
        if multiline_delim is None and stripped.startswith("["):
            header = stripped.split("#", 1)[0].strip()
            if header == "[package]":
                in_package = True
                continue
            if in_package:
                break
        elif in_package:
            pkg_lines.append(line)
            for delim in ('"""', "'''"):
                if delim in line and line.count(delim) % 2 == 1:
                    if multiline_delim is None:
                        multiline_delim = delim
                    elif multiline_delim == delim:
                        multiline_delim = None

    section = _strip_toml_comments("\n".join(pkg_lines))
    result: dict[str, object] = {}

    for key in ("license", "license-file", "repository", "homepage"):
        m = re.search(
            rf'^{re.escape(key)}\s*=\s*("(?:\\.|[^"\\])*"|\'[^\']*\')',
            section,
            re.MULTILINE,
        )
        if m:
            result[key] = _unescape_toml_string(m.group(1))

    authors = _extract_toml_array(section, "authors")
    if authors is not None:
        result["authors"] = authors

    return result


def parse_manifest_package(raw: bytes) -> dict:
    if tomllib is not None:
        return tomllib.loads(raw.decode("utf-8")).get("package", {})
    return _parse_package_section_fallback(raw)


def load_lock_packages(lock_path: Path) -> list[tuple[str, str]]:
    raw = lock_path.read_bytes()
    if tomllib is not None:
        lock = tomllib.loads(raw.decode("utf-8"))
        pkgs = [
            (pkg["name"], pkg["version"])
            for pkg in lock.get("package", [])
            if pkg.get("source")
        ]
    else:
        text = raw.decode("utf-8").replace("\r\n", "\n")
        pkgs = []
        for block in re.split(r"(?m)^\[\[package\]\]\s*$", text)[1:]:
            name_m = re.search(r'^name\s*=\s*"([^"]+)"', block, re.MULTILINE)
            ver_m = re.search(r'^version\s*=\s*"([^"]+)"', block, re.MULTILINE)
            src_m = re.search(r'^source\s*=\s*"([^"]+)"', block, re.MULTILINE)
            if name_m and ver_m and src_m:
                pkgs.append((name_m.group(1), ver_m.group(1)))
    pkgs.sort(key=lambda item: (item[0], item[1]))
    return pkgs


def build_registry_index(home: Path) -> tuple[dict[str, Path], dict[str, Path]]:
    src_map: dict[str, Path] = {}
    cache_map: dict[str, Path] = {}
    src_root = home / "registry" / "src"
    if src_root.is_dir():
        for idx_dir in sorted(src_root.iterdir()):
            if not idx_dir.is_dir():
                continue
            for entry in sorted(idx_dir.iterdir()):
                if entry.is_dir() and entry.name not in src_map:
                    src_map[entry.name] = entry
    cache_root = home / "registry" / "cache"
    if cache_root.is_dir():
        for idx_dir in sorted(cache_root.iterdir()):
            if not idx_dir.is_dir():
                continue
            for entry in sorted(idx_dir.iterdir()):
                if entry.is_file() and entry.name.endswith(".crate"):
                    key = entry.name[:-6]
                    if key not in cache_map:
                        cache_map[key] = entry
    return src_map, cache_map


def _classify_rel_path(rel_path: str) -> str | None:
    parts = rel_path.split("/")
    filename = parts[-1]
    ext = Path(filename).suffix.lower()
    if ext in SOURCE_CODE_EXTS:
        return None
    if len(parts) == 1:
        if NOTICE_RE.match(filename):
            return "notice"
        if LICENSE_RE.match(filename):
            return "license"
        return None
    if parts[0] == "src":
        if NOTICE_RE.match(filename):
            return "notice"
        if LICENSE_RE.match(filename):
            return "license"
    return None


def read_crate_from_dir(crate_dir: Path) -> tuple[dict, list[tuple[str, str]], list[tuple[str, str]]]:
    pkg = parse_manifest_package((crate_dir / "Cargo.toml").read_bytes())
    license_file = pkg.get("license-file")

    notices: list[tuple[str, str]] = []
    licenses: list[tuple[str, str]] = []
    seen: set[str] = set()

    rel_files: list[tuple[str, Path]] = []
    for entry in sorted(crate_dir.iterdir(), key=lambda p: p.name):
        if entry.is_file():
            rel_files.append((entry.name, entry))
    src_dir = crate_dir / "src"
    if src_dir.is_dir():
        for path in sorted(src_dir.rglob("*"), key=lambda p: p.relative_to(crate_dir).as_posix()):
            if path.is_file():
                rel_files.append((path.relative_to(crate_dir).as_posix(), path))

    for rel, path in sorted(rel_files, key=lambda item: item[0]):
        kind = _classify_rel_path(rel)
        if kind == "notice":
            notices.append((rel, normalize_text(path.read_bytes())))
            seen.add(rel)
        elif kind == "license":
            licenses.append((rel, normalize_text(path.read_bytes())))
            seen.add(rel)

    if isinstance(license_file, str):
        rel = license_file.lstrip("./").replace("\\", "/")
        if rel not in seen:
            lf_path = crate_dir / rel
            if lf_path.is_file():
                licenses.append((rel, normalize_text(lf_path.read_bytes())))

    return pkg, notices, licenses


def read_crate_from_tarball(crate_file: Path) -> tuple[dict, list[tuple[str, str]], list[tuple[str, str]]]:
    with tarfile.open(crate_file, "r:gz") as tf:
        members = {m.name: m for m in tf.getmembers() if m.isfile()}
        prefix = next((name.split("/", 1)[0] for name in sorted(members) if "/" in name), "")
        manifest_member = members.get(f"{prefix}/Cargo.toml")
        if manifest_member is None:
            raise SystemExit(f"依赖包缺少 Cargo.toml: {crate_file}")
        extracted = tf.extractfile(manifest_member)
        assert extracted is not None
        pkg = parse_manifest_package(extracted.read())
        license_file = pkg.get("license-file")

        notices: list[tuple[str, str]] = []
        licenses: list[tuple[str, str]] = []
        seen: set[str] = set()

        for full_name in sorted(members):
            if not full_name.startswith(prefix + "/"):
                continue
            rel = full_name[len(prefix) + 1 :]
            kind = _classify_rel_path(rel)
            if kind == "notice":
                data = tf.extractfile(members[full_name])
                assert data is not None
                notices.append((rel, normalize_text(data.read())))
                seen.add(rel)
            elif kind == "license":
                data = tf.extractfile(members[full_name])
                assert data is not None
                licenses.append((rel, normalize_text(data.read())))
                seen.add(rel)

        if isinstance(license_file, str):
            rel = license_file.lstrip("./").replace("\\", "/")
            if rel not in seen:
                target = members.get(f"{prefix}/{rel}")
                if target is not None:
                    data = tf.extractfile(target)
                    assert data is not None
                    licenses.append((rel, normalize_text(data.read())))

        return pkg, notices, licenses


def verify_license_expression(crate_id: str, expr: str) -> None:
    if not expr or expr == "UNKNOWN":
        raise SystemExit(f"依赖 {crate_id} 缺少有效的 license 字段")
    # 允许带宽松备选方案的多协议（如 MIT OR Apache-2.0 OR LGPL-2.1-or-later），拒绝纯 Copyleft 依赖。
    if COPYLEFT_RE.search(expr):
        alternatives = [part.strip() for part in re.split(r"\s+OR\s+|/", expr)]
        if not any(PERMISSIVE_RE.search(alt) and not COPYLEFT_RE.search(alt) for alt in alternatives):
            raise SystemExit(f"检测到需要人工复核的 Copyleft 依赖: {crate_id} ({expr})")


def generate_notices() -> str:
    pkgs = load_lock_packages(LOCK_PATH)
    src_map, cache_map = build_registry_index(cargo_home())

    inventory_lines: list[str] = []
    notice_groups: dict[str, list[str]] = {}
    license_groups: dict[str, list[str]] = {}
    no_file_licenses: list[tuple[str, str]] = []
    missing: list[str] = []

    for name, version in pkgs:
        key = f"{name}-{version}"
        if key in src_map:
            pkg, notices, licenses = read_crate_from_dir(src_map[key])
        elif key in cache_map:
            pkg, notices, licenses = read_crate_from_tarball(cache_map[key])
        else:
            missing.append(key)
            continue

        lic_expr = str(pkg.get("license") or pkg.get("license-file") or "UNKNOWN")
        verify_license_expression(f"{name} {version}", lic_expr)

        url = str(pkg.get("repository") or pkg.get("homepage") or "")
        authors = pkg.get("authors") or []
        parts = [f"- {name} {version} | {lic_expr}"]
        if url:
            parts.append(url)
        if authors:
            parts.append("Authors: " + ", ".join(str(a) for a in authors))
        inventory_lines.append(" | ".join(parts))

        if not licenses:
            no_file_licenses.append((f"{name} {version}", lic_expr))

        for fname, text in notices:
            if text:
                notice_groups.setdefault(text, []).append(f"{name} {version} ({fname})")
        for fname, text in licenses:
            if text:
                license_groups.setdefault(text, []).append(f"{name} {version} ({fname})")

    if missing:
        sample = ", ".join(missing[:10])
        raise SystemExit(
            f"本地 Cargo 缓存缺少 {len(missing)} 个依赖包（例如: {sample}）。"
            "请先运行 `cargo fetch --locked` 后重试。"
        )

    all_license_text = "\n".join(license_groups)
    if "Apache License" not in all_license_text or "Version 2.0, January 2004" not in all_license_text:
        raise SystemExit("生成结果缺少 Apache License 2.0 完整文本")
    if "Permission is hereby granted, free of charge" not in all_license_text:
        raise SystemExit("生成结果缺少 MIT License 完整文本")
    if not any("CPUI" in text for text in notice_groups):
        raise SystemExit("生成结果缺少 CPUI 的 NOTICE 声明")

    # 确保未随 .crate 附带独立 LICENSE 文件的依赖，其 SPDX 协议文本已在 Section 3 中完整收录。
    for crate_id, lic_expr in no_file_licenses:
        alternatives = [part.strip() for part in re.split(r"\s+OR\s+|/", lic_expr)]
        if not any(alt in ("MIT", "Apache-2.0", "Zlib") for alt in alternatives):
            raise SystemExit(f"依赖 {crate_id} 未附带 LICENSE 文件且协议 ({lic_expr}) 未确认标准全文收录")

    out: list[str] = [
        "Vellir — Third-Party Software Notices and Licenses",
        "==================================================",
        "",
        "Vellir itself is licensed under the MIT License (see LICENSE).",
        "",
        "Vellir incorporates third-party open-source Rust crates listed in Cargo.lock,",
        "including CPUI (licensed under the Apache License, Version 2.0). In accordance",
        "with the Apache License 2.0 (Section 4), MIT, BSD, ISC, Unicode-3.0, and Zlib",
        "licenses, this file reproduces all upstream NOTICE files, component attributions,",
        "and verbatim third-party license and copyright texts.",
        "",
        "Trademark Notice: The Apache License, Version 2.0 does not grant permission to",
        "use the CPUI name or logo; see https://github.com/DEEIX-AI/cpui/blob/main/TRADEMARKS.md.",
        "",
        f"Total third-party crates covered: {len(pkgs)}",
        "Generated automatically from Cargo.lock via `python3 packaging/licenses/generate.py`.",
        "",
        "================================================================================",
        "SECTION 1: UPSTREAM NOTICE AND ATTRIBUTION FILES",
        "================================================================================",
        "",
    ]

    sorted_notices = sorted(notice_groups.items(), key=lambda kv: kv[1][0])
    for idx, (text, owners) in enumerate(sorted_notices, start=1):
        out.append(f"--- Notice {idx}: {', '.join(owners)} ---")
        out.append("")
        out.append(text)
        out.append("")

    out.extend([
        "================================================================================",
        "SECTION 2: THIRD-PARTY COMPONENT INVENTORY (Cargo.lock)",
        "================================================================================",
        "",
        *inventory_lines,
        "",
        "================================================================================",
        "SECTION 3: THIRD-PARTY LICENSE AND COPYRIGHT TEXTS",
        "================================================================================",
        "",
        "Note: Some crates publish only an SPDX license identifier in Cargo.toml (listed",
        "in Section 2) without bundling a standalone license file inside their .crate",
        "archive. Those crates are governed by the corresponding verbatim license text(s)",
        "reproduced below (such as Apache License 2.0, MIT, or Zlib).",
        "",
    ])

    sorted_licenses = sorted(license_groups.items(), key=lambda kv: (-len(kv[1]), kv[1][0]))
    for idx, (text, owners) in enumerate(sorted_licenses, start=1):
        out.append(f"--- License Text {idx} ({len(owners)} crate(s)) ---")
        out.append("Applies to: " + ", ".join(owners))
        out.append("")
        out.append(text)
        out.append("")

    return "\n".join(out).rstrip() + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description="生成或校验 THIRD-PARTY-NOTICES.txt")
    parser.add_argument("--check", action="store_true", help="仅校验现有文件是否与 Cargo.lock 同步")
    args = parser.parse_args()

    content = generate_notices()
    if args.check:
        if not OUTPUT_PATH.is_file():
            raise SystemExit("缺少 THIRD-PARTY-NOTICES.txt，请运行 `python3 packaging/licenses/generate.py` 生成")
        current = OUTPUT_PATH.read_bytes().decode("utf-8")
        if current != content:
            raise SystemExit("THIRD-PARTY-NOTICES.txt 与 Cargo.lock 不同步，请运行 `python3 packaging/licenses/generate.py` 更新")
        print(f"THIRD-PARTY-NOTICES.txt 校验通过 ({len(content.encode('utf-8'))} bytes)")
        return

    OUTPUT_PATH.write_bytes(content.encode("utf-8"))
    print(f"已生成 {OUTPUT_PATH} ({len(content.encode('utf-8'))} bytes)")


if __name__ == "__main__":
    main()
