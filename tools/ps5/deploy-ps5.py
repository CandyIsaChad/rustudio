#!/usr/bin/env python3
"""Upload a packaged PS5 title folder (e.g. PPSA98777) to /data/homebrew/<TITLE_ID> via FTP."""
import ftplib
import os
import sys
from pathlib import Path


def ensure_dir(ftp: ftplib.FTP, remote_dir: str) -> None:
    parts = [p for p in remote_dir.split("/") if p]
    cur = ""
    for part in parts:
        cur += "/" + part
        try:
            ftp.cwd(cur)
        except ftplib.error_perm:
            ftp.mkd(cur)
            ftp.cwd(cur)


def upload_file(ftp: ftplib.FTP, local_path: Path, remote_path: str) -> None:
    tmp_path = remote_path + ".upload"
    with local_path.open("rb") as f:
        ftp.storbinary(f"STOR {tmp_path}", f, blocksize=262144)
    try:
        resp = ftp.sendcmd(f"DELE {remote_path}")
        if not resp.startswith("2"):
            pass
    except ftplib.all_errors:
        pass
    ftp.rename(tmp_path, remote_path)
    print(f"  uploaded {remote_path} ({local_path.stat().st_size:,} bytes)")


def main() -> int:
    if len(sys.argv) < 3:
        print(f"usage: {sys.argv[0]} <ps5-ip> <title-dir> [ftp-port]", file=sys.stderr)
        return 2
    host = sys.argv[1]
    title_dir = Path(sys.argv[2]).resolve()
    port = int(sys.argv[3]) if len(sys.argv) > 3 else 2121
    title_id = title_dir.name
    remote_root = f"/data/homebrew/{title_id}"

    ftp = ftplib.FTP()
    ftp.connect(host, port, timeout=30)
    ftp.login()
    ensure_dir(ftp, remote_root)

    # Publish eboot.bin and sce_sys/param.json last so ShadowMount sees complete files.
    files = []
    for root, _, names in os.walk(title_dir):
        for name in sorted(names):
            lp = Path(root) / name
            rel = lp.relative_to(title_dir).as_posix()
            files.append((lp, rel))

    def priority(item):
        rel = item[1]
        if rel == "sce_sys/param.json":
            return (2, rel)
        if rel == "eboot.bin":
            return (1, rel)
        return (0, rel)

    for lp, rel in sorted(files, key=priority):
        remote_path = f"{remote_root}/{rel}"
        ensure_dir(ftp, os.path.dirname(remote_path))
        upload_file(ftp, lp, remote_path)

    ftp.quit()
    print(f"Deployed {title_id} to {host}:{port}{remote_root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
