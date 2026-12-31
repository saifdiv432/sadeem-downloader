#!/usr/bin/env python3
"""Sign browser-extension-firefox/ via Mozilla Add-ons (AMO) API v5 (unlisted channel).

Requires environment variables:
  AMO_JWT_ISSUER
  AMO_JWT_SECRET

Usage:
  python3 scripts/sign_firefox_xpi.py [source_dir] [output_xpi_path]
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import json
import os
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import zipfile

AMO_BASE = "https://addons.mozilla.org/api/v5"


def _b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def make_jwt(issuer: str, secret: str) -> str:
    now = int(time.time())
    hdr = _b64url(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    pay = _b64url(
        json.dumps(
            {
                "iss": issuer,
                "jti": str(uuid.uuid4()),
                "iat": now,
                "exp": now + 180,
            },
            separators=(",", ":"),
        ).encode()
    )
    msg = f"{hdr}.{pay}".encode("ascii")
    sig = _b64url(hmac.new(secret.encode("utf-8"), msg, hashlib.sha256).digest())
    return f"{hdr}.{pay}.{sig}"


def amo_request(method: str, url: str, issuer: str, secret: str, *, json_body=None, multipart=None):
    headers = {"Authorization": f"JWT {make_jwt(issuer, secret)}"}
    data = None
    if json_body is not None:
        data = json.dumps(json_body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    elif multipart is not None:
        boundary = f"----SadeemAMO{uuid.uuid4().hex}"
        chunks: list[bytes] = []
        for name, value in multipart:
            chunks.append(f"--{boundary}\r\n".encode())
            if isinstance(value, tuple):
                filename, content_type, raw = value
                chunks.append(
                    f'Content-Disposition: form-data; name="{name}"; filename="{filename}"\r\n'
                    f"Content-Type: {content_type}\r\n\r\n".encode()
                )
                chunks.append(raw)
                chunks.append(b"\r\n")
            else:
                chunks.append(f'Content-Disposition: form-data; name="{name}"\r\n\r\n'.encode())
                chunks.append(str(value).encode("utf-8"))
                chunks.append(b"\r\n")
        chunks.append(f"--{boundary}--\r\n".encode())
        data = b"".join(chunks)
        headers["Content-Type"] = f"multipart/form-data; boundary={boundary}"

    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            raw = resp.read()
            ct = resp.headers.get("Content-Type", "")
            if "json" in ct:
                return resp.status, json.loads(raw.decode("utf-8"))
            return resp.status, raw
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(body)
        except Exception:
            parsed = body
        return e.code, parsed


def pack_extension(src_dir: str, zip_path: str) -> tuple[str, str]:
    manifest_path = os.path.join(src_dir, "manifest.json")
    with open(manifest_path, "r", encoding="utf-8") as f:
        manifest = json.load(f)
    guid = manifest["browser_specific_settings"]["gecko"]["id"]
    version = manifest["version"]
    with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED) as zf:
        for root, dirs, files in os.walk(src_dir):
            dirs[:] = sorted(d for d in dirs if not d.startswith("."))
            for fname in sorted(files):
                if fname.startswith(".") or fname.endswith(".xpi"):
                    continue
                full = os.path.join(root, fname)
                rel = os.path.relpath(full, src_dir)
                zf.write(full, rel)
    return guid, version


def main() -> int:
    issuer = os.environ.get("AMO_JWT_ISSUER", "").strip()
    secret = os.environ.get("AMO_JWT_SECRET", "").strip()
    if not issuer or not secret:
        print("ERROR: AMO_JWT_ISSUER and AMO_JWT_SECRET env vars are required.", file=sys.stderr)
        return 2

    src_dir = sys.argv[1] if len(sys.argv) > 1 else "browser-extension-firefox"
    out_xpi = sys.argv[2] if len(sys.argv) > 2 else "dist/sadeem-downloader@sadeem.os.xpi"

    with tempfile.TemporaryDirectory() as td:
        zip_path = os.path.join(td, "addon.zip")
        guid, version = pack_extension(src_dir, zip_path)
        zip_bytes = open(zip_path, "rb").read()
        print(f"Packed {src_dir} ({guid} v{version}, {len(zip_bytes)} bytes)")

        # 1. Upload to AMO v5
        status, up = amo_request(
            "POST",
            f"{AMO_BASE}/addons/upload/",
            issuer,
            secret,
            multipart=[
                ("channel", "unlisted"),
                ("upload", ("addon.zip", "application/zip", zip_bytes)),
            ],
        )
        if status not in (200, 201):
            print(f"Upload failed (HTTP {status}): {up}", file=sys.stderr)
            return 1
        upload_uuid = up["uuid"]
        print(f"Uploaded to AMO (uuid={upload_uuid}), polling validation...")

        # 2. Poll validation
        deadline = time.time() + 180
        while time.time() < deadline:
            st, info = amo_request("GET", f"{AMO_BASE}/addons/upload/{upload_uuid}/", issuer, secret)
            if st != 200:
                print(f"Poll upload failed (HTTP {st}): {info}", file=sys.stderr)
                return 1
            if info.get("processed"):
                if not info.get("valid"):
                    print("AMO validation FAILED:", json.dumps(info.get("validation"), indent=2), file=sys.stderr)
                    return 1
                print("AMO validation PASSED!")
                break
            time.sleep(3)
        else:
            print("Timed out waiting for AMO validation.", file=sys.stderr)
            return 1

        # 3. Check if addon already exists on AMO, then create addon or version
        qguid = urllib.parse.quote(guid, safe="")
        st_exist, exist_info = amo_request("GET", f"{AMO_BASE}/addons/addon/{qguid}/", issuer, secret)
        if st_exist == 200:
            print(f"Addon {guid} exists on AMO; submitting new unlisted version {version}...")
            st_sub, sub_info = amo_request(
                "POST",
                f"{AMO_BASE}/addons/addon/{qguid}/versions/",
                issuer,
                secret,
                json_body={"upload": upload_uuid},
            )
            if st_sub not in (200, 201):
                print(f"Version submit failed (HTTP {st_sub}): {sub_info}", file=sys.stderr)
                return 1
            ver_id = sub_info["id"]
        else:
            print(f"Creating new unlisted addon {guid} v{version} on AMO...")
            st_sub, sub_info = amo_request(
                "POST",
                f"{AMO_BASE}/addons/addon/",
                issuer,
                secret,
                json_body={"version": {"upload": upload_uuid}},
            )
            if st_sub not in (200, 201):
                print(f"Addon create failed (HTTP {st_sub}): {sub_info}", file=sys.stderr)
                return 1
            ver_id = sub_info["version"]["id"]

        # 4. Poll version until signed file URL is ready
        print(f"Submitted version id={ver_id}, waiting for Mozilla signature...")
        dl_url = None
        deadline = time.time() + 300
        while time.time() < deadline:
            st_v, vinfo = amo_request(
                "GET", f"{AMO_BASE}/addons/addon/{qguid}/versions/{ver_id}/", issuer, secret
            )
            if st_v == 200:
                fobj = vinfo.get("file") or {}
                fstatus = fobj.get("status", "")
                if fstatus == "public" and fobj.get("url"):
                    dl_url = fobj["url"]
                    break
                if fstatus in ("disabled", "rejected"):
                    print(f"AMO rejected version: {vinfo}", file=sys.stderr)
                    return 1
                print(f"  status={fstatus or 'pending'}...")
            time.sleep(5)
        if not dl_url:
            print("Timed out waiting for signed XPI download URL.", file=sys.stderr)
            return 1

        # 5. Download signed XPI
        print(f"Downloading signed XPI from {dl_url}...")
        st_dl, xpi_bytes = amo_request("GET", dl_url, issuer, secret)
        if st_dl != 200 or not isinstance(xpi_bytes, (bytes, bytearray)):
            print(f"Failed downloading XPI (HTTP {st_dl})", file=sys.stderr)
            return 1

        os.makedirs(os.path.dirname(os.path.abspath(out_xpi)), exist_ok=True)
        with open(out_xpi, "wb") as f:
            f.write(xpi_bytes)

        # Verify META-INF/mozilla.rsa signature inside the downloaded XPI!
        with zipfile.ZipFile(out_xpi, "r") as zf:
            names = set(zf.namelist())
            assert "META-INF/mozilla.rsa" in names and "META-INF/mozilla.sf" in names, (
                f"Downloaded XPI missing Mozilla signature! Files: {sorted(names)[:10]}"
            )
        sha = hashlib.sha256(xpi_bytes).hexdigest()
        print(f"SUCCESS! Signed XPI verified (META-INF/mozilla.rsa present): {out_xpi} ({len(xpi_bytes)} bytes, sha256={sha})")
        return 0


if __name__ == "__main__":
    sys.exit(main())
