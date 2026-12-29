"""从 CHANGELOG.md 提取发布说明，有更新密钥时签发桌面端更新清单。"""

import hashlib
import os
import re
import subprocess
import sys
import tempfile
from datetime import date
from pathlib import Path


# 只展示本版本的列表项，去掉标题、链接和行内格式，长条目优先在标点处截断。
def update_notes(markdown):
    notes = []
    for item in re.findall(r"^[-*+] +(.+)$", markdown, re.MULTILINE):
        text = re.sub(r"!?\[([^\]]+)\]\([^)]+\)", r"\1", item)
        text = re.sub(r"\*\*|__|~~|`", "", text).strip()
        if len(text) > 120:
            end = max(text.rfind(mark, 50, 120) for mark in "。；，")
            text = text[:end] + "。" if end >= 0 else text[:119] + "…"
        if text:
            notes.append(text)
        if len(notes) == 12:
            break
    if not notes:
        raise SystemExit("CHANGELOG.md 当前版本缺少更新条目")
    return notes


# 核对 Ed25519 公钥并签名，私钥仅经标准输入交给 OpenSSL，临时文件只存放公开的清单正文。
def sign(payload, public_key, private_key):
    der = subprocess.check_output(["openssl", "pkey", "-pubout", "-outform", "DER", "-passin", "pass:"], input=private_key)
    # Ed25519 的 SubjectPublicKeyInfo 由固定的 DER 头和 32 字节原始公钥组成。
    if der.hex() != "302a300506032b6570032100" + public_key:
        raise SystemExit("更新私钥与应用内置的 Ed25519 公钥不匹配")
    with tempfile.NamedTemporaryFile() as body:
        body.write(payload)
        body.flush()
        return subprocess.check_output(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", "/dev/stdin", "-passin", "pass:", "-in", body.name], input=private_key)


# 保留 GitHub 使用的完整 Markdown，签名原文统一使用 UTF-8 和 LF。
def main():
    version, directory = sys.argv[1:]
    changelog = Path("CHANGELOG.md").read_text(encoding="utf-8")
    sections = re.findall(rf"^## +\[v{re.escape(version)}\]([^\n]*)\n(.*?)(?=^## +|\Z)", changelog, re.MULTILINE | re.DOTALL)
    if len(sections) != 1 or not sections[0][1].strip():
        raise SystemExit("CHANGELOG.md 缺少当前版本的更新说明或有重复版本")
    heading, markdown = sections[0]
    Path("release-notes.md").write_text(markdown.strip() + "\n", encoding="utf-8")

    public_key = os.environ.get("VELLIR_UPDATE_PUBLIC_KEY", "")
    private_key = os.environ.pop("VELLIR_UPDATE_PRIVATE_KEY", "").encode("ascii")
    if not public_key and not private_key:
        return
    if not re.fullmatch("[0-9a-f]{64}", public_key) or not private_key:
        raise SystemExit("请同时配置 64 位小写十六进制更新公钥和 PEM 私钥")

    released = date.fromisoformat(heading.strip().removeprefix("- "))
    lines = [f"Vellir {version} {released}"]
    assets = Path(directory)
    for suffix in ("macos-arm64.tar.gz", "macos-x64.tar.gz", "windows-x64.exe"):
        name = f"Vellir-v{version}-{suffix}"
        package = (assets / name).read_bytes()
        if not package:
            raise SystemExit(f"更新包为空 {name}")
        lines.append(f"{name} {len(package)} {hashlib.sha256(package).hexdigest()}")
    payload = "\n".join([*lines, "", *update_notes(markdown), ""]).encode("utf-8")
    if len(payload) + 129 > 32 * 1024:
        raise SystemExit("签名清单超过 32 KiB")
    signature = sign(payload, public_key, private_key)
    (assets / "Vellir-update.txt").write_bytes(signature.hex().encode("ascii") + b"\n" + payload)


if __name__ == "__main__":
    main()
