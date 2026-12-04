#!/usr/bin/env python3
"""Publish and download signed CowPlay releases over the R2 static mirror layout."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.parse import urlsplit


PACKAGING = Path(__file__).resolve().parents[1] / "packaging"
R2_PREFIX = "cowplay/"
LATEST = R2_PREFIX + "api/latest.json"
RELEASES = R2_PREFIX + "releases"
CATALOG_SIGNATURE = "cowplay-latest.sig"
MANIFEST = "cowplay-release.json"
MANIFEST_SIGNATURE = "cowplay-release.sig"
SUMS = "SHA256SUMS"
SUMS_SIGNATURE = "SHA256SUMS.sig"
INDEX = "packages.adb"
PUBLIC_KEY = "release-key.pem"
MAX_METADATA = 1024 * 1024
MAX_FILE = 128 * 1024 * 1024
NUMBER = r"(0|[1-9][0-9]{0,8})"
VERSION = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}-r{NUMBER}")
R2_CREDENTIALS = ("R2_ACCESS_KEY_ID", "R2_SECRET_ACCESS_KEY", "R2_SESSION_TOKEN")
CLOUDFLARE_ID = re.compile(r"[0-9a-f]{32}")
BUCKET_NAME = re.compile(r"[a-z0-9][a-z0-9-]{1,61}[a-z0-9]")
DNS_LABEL = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")


class ReleaseError(ValueError):
    pass


def env_without_credentials():
    return {name: value for name, value in os.environ.items()
            if name not in (*R2_CREDENTIALS, "CLOUDFLARE_API_TOKEN", "RELEASE_SIGNING_KEY")}


def version_number(value):
    match = VERSION.fullmatch(value) if isinstance(value, str) else None
    if not match:
        raise ReleaseError("Package version must use X.Y.Z-rN")
    return tuple(map(int, match.groups()))


def release_tag(version):
    version_number(version)
    return "v" + version.removesuffix("-r0")


def version_from_tag(tag):
    version = tag.removeprefix("v")
    if "-r" not in version:
        version += "-r0"
    if release_tag(version) != tag:
        raise ReleaseError("Use a canonical release tag such as v0.0.2-r43")
    return version


def asset_prefix(version):
    return f"{RELEASES}/{release_tag(version)}"


def package_specs(version):
    return [
        ("cowplay", "aarch64_generic", f"cowplay-{version}-aarch64_generic.apk"),
        ("luci-app-cowplay", "noarch", f"luci-app-cowplay-{version}-noarch.apk"),
    ]


def signed_names(version):
    openwrt = {name for _, _, name in package_specs(version)} | {
        INDEX, PUBLIC_KEY, MANIFEST, MANIFEST_SIGNATURE, CATALOG_SIGNATURE,
    }
    linux = {
        f"cowplay-{version}-linux-x86_64.tar.gz", f"cowplay-{version}-linux-arm64.tar.gz",
        "cowplay-updater-aarch64", "install-linux-from-github.sh", "install-openwrt-from-github.sh",
    }
    return openwrt, openwrt | linux


def file_limit(name):
    if name.endswith(".sig") or name == PUBLIC_KEY:
        return 16384
    if name.endswith((".apk", ".tar.gz")) or name == "cowplay-updater-aarch64":
        return MAX_FILE
    return MAX_METADATA


def check_file(path):
    if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= file_limit(path.name):
        raise ReleaseError(f"Missing or invalid file: {path.name}")


def digest(path):
    check_file(path)
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ReleaseError("JSON contains duplicate fields")
    return fields


def read_json(path):
    check_file(path)
    try:
        data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_fields)
    except (json.JSONDecodeError, UnicodeError) as error:
        raise ReleaseError(f"Invalid JSON: {path.name}") from error
    if not isinstance(data, dict):
        raise ReleaseError(f"Invalid JSON object: {path.name}")
    return data


def verify_signature(key, data, signature, *, openssl="openssl"):
    check_file(data)
    check_file(signature)
    result = subprocess.run(
        [openssl, "dgst", "-sha256", "-verify", key, "-signature", signature, data],
        capture_output=True, env=env_without_credentials(),
    )
    if result.returncode != 0:
        raise ReleaseError(f"Signature verification failed: {data.name}")


def read_catalog(path):
    catalog = read_json(path)
    prefix = "/" + asset_prefix(catalog.get("version"))
    manifest_hash = catalog.get("manifest_sha256")
    if (
        catalog.get("channel") not in ("stable", "dev")
        or catalog.get("manifest") != f"{prefix}/{MANIFEST}"
        or catalog.get("signature") != f"{prefix}/{MANIFEST_SIGNATURE}"
        or catalog.get("apk_index", f"{prefix}/{INDEX}") != f"{prefix}/{INDEX}"
        or catalog.get("checksums", f"{prefix}/{SUMS}") != f"{prefix}/{SUMS}"
        or not isinstance(manifest_hash, str)
        or re.fullmatch(r"[0-9a-f]{64}", manifest_hash) is None
    ):
        raise ReleaseError("Catalog does not match the CowPlay mirror layout")
    return catalog


def read_checksums(assets, version, key, *, openssl="openssl"):
    sums = assets / SUMS
    verify_signature(key, sums, assets / SUMS_SIGNATURE, openssl=openssl)
    hashes = {}
    try:
        lines = sums.read_text(encoding="ascii").splitlines()
    except UnicodeError as error:
        raise ReleaseError("Invalid SHA256SUMS") from error
    for line in lines:
        value, separator, name = line.partition("  ")
        if not separator or not re.fullmatch(r"[0-9a-f]{64}", value) or name in hashes:
            raise ReleaseError("Invalid SHA256SUMS entry")
        hashes[name] = value
    if set(hashes) not in signed_names(version):
        raise ReleaseError("SHA256SUMS contains missing or unexpected attachments")
    return hashes


def verify_assets(assets, version, key, hashes, *, openssl="openssl"):
    if {path.name for path in assets.iterdir()} != hashes.keys() | {SUMS, SUMS_SIGNATURE}:
        raise ReleaseError("Release directory contains missing or unexpected files")
    for name, expected in hashes.items():
        if digest(assets / name) != expected:
            raise ReleaseError(f"SHA-256 mismatch: {name}")
    if (assets / PUBLIC_KEY).read_bytes() != key.read_bytes():
        raise ReleaseError("The release public key differs from the trusted key")

    verify_signature(key, assets / MANIFEST, assets / MANIFEST_SIGNATURE, openssl=openssl)
    manifest = read_json(assets / MANIFEST)
    repository = read_json(PACKAGING / "release-policy.json")["repository"]
    if (
        set(manifest) != {
            "schema", "repository", "version", "tag", "platform", "arch",
            "openwrt_releases", "upgrade_from", "packages",
        }
        or type(manifest["schema"]) is not int or manifest["schema"] != 1
        or manifest["repository"] != repository
        or manifest.get("version") != version or manifest.get("tag") != release_tag(version)
        or manifest.get("platform") != "openwrt-apk" or manifest.get("arch") != "aarch64_generic"
    ):
        raise ReleaseError("Signed manifest belongs to a different repository, version or platform")
    firmware, upgrade_from = manifest["openwrt_releases"], manifest["upgrade_from"]
    if (
        not isinstance(firmware, list) or not firmware
        or any(not isinstance(item, str) or not re.fullmatch(r"\d+\.\d+\.\d+", item) for item in firmware)
        or not isinstance(upgrade_from, list)
    ):
        raise ReleaseError("Signed manifest has invalid firmware compatibility")
    for source_version in upgrade_from:
        version_number(source_version)
    expected = [
        {"name": name, "arch": arch, "file": filename, "size": (assets / filename).stat().st_size,
         "sha256": hashes[filename]}
        for name, arch, filename in package_specs(version)
    ]
    if manifest["packages"] != expected or any(type(pkg["size"]) is not int for pkg in manifest["packages"]):
        raise ReleaseError("Signed manifest does not match the two APK files")
    return hashes | {name: digest(assets / name) for name in (SUMS, SUMS_SIGNATURE)}


def public_origin(host):
    if any(character.isspace() or ord(character) < 32 or character in "?#\\" for character in host):
        raise ReleaseError("Provide the public HTTPS hostname, optionally with a port")
    url = urlsplit(host if "://" in host else f"https://{host}")
    if url.scheme != "https" or not url.hostname or url.username is not None or url.path not in ("", "/"):
        raise ReleaseError("Provide the public HTTPS hostname, optionally with a port")
    # Accessing .port rejects malformed ports.
    if url.port == 0:
        raise ReleaseError("Invalid public HTTPS port")
    return f"https://{url.netloc}"


def r2_credentials(account_key, secret, token=""):
    if any(
        not isinstance(value, str) or any(character < "!" or character > "~" for character in value)
        for value in (account_key, secret, token)
    ) or not account_key or not secret or ":" in account_key:
        raise ReleaseError("Invalid R2 S3 credentials for the release bucket")
    user = json.dumps(f"{account_key}:{secret}")
    lines = ['aws-sigv4 = "aws:amz:auto:s3"', f"user = {user}"]
    if token:
        lines.append(f"header = {json.dumps(f'x-amz-security-token: {token}')}")
    return "\n".join(lines) + "\n"


def configured_host():
    host = os.environ.get("R2_HOST", "").lower()
    labels = host.split(".")
    if len(host) > 253 or len(labels) < 2 or not all(DNS_LABEL.fullmatch(label) for label in labels):
        raise ReleaseError("Set R2_HOST to the bucket's custom DNS hostname, without a scheme, port or path")
    if not os.environ.get("CLOUDFLARE_API_TOKEN"):
        raise ReleaseError("Set CLOUDFLARE_API_TOKEN to a Cloudflare account API token for the release")
    return host


def cloudflare(account, *args, missing_bucket=False, response_type=dict):
    env = {name: value for name, value in os.environ.items()
           if name not in (*R2_CREDENTIALS, "RELEASE_SIGNING_KEY", "CLOUDFLARE_ACCOUNT_ID")}
    env["CI"] = "true"
    if account is not None:
        env["CLOUDFLARE_ACCOUNT_ID"] = account
    action = " ".join(args[:4])
    try:
        result = subprocess.run(["cf", *args], env=env,
                                capture_output=True, text=True, timeout=30)
    except FileNotFoundError as error:
        raise ReleaseError("Install the official Cloudflare CLI (cf) on PATH") from error
    except subprocess.TimeoutExpired as error:
        raise ReleaseError(f"cf {action} timed out") from error
    if result.returncode != 0:
        stderr = re.sub(r"\x1b\[[0-9;]*m", "", result.stderr)
        status = re.search(r"\b([45][0-9]{2}) [^\n]* · HTTP ", stderr)
        codes = re.findall(r"\[([0-9]{4,})\]", stderr)
        if missing_bucket and status and status[1] == "404" and "10006" in codes:
            return None
        detail = [f"exit {result.returncode}"]
        if status:
            detail.append(f"HTTP {status[1]}")
        if codes:
            detail.append("Cloudflare " + ", ".join(codes))
        raise ReleaseError(f"cf {action} failed ({', '.join(detail)}); check the Cloudflare token and its permissions")
    response = json.loads(result.stdout)
    if not isinstance(response, response_type):
        raise ReleaseError(f"Unexpected response from cf {action}")
    return response


def find_zone(host):
    labels = host.split(".")
    for index in range(len(labels) - 1):
        name = ".".join(labels[index:])
        zones = cloudflare(None, "zones", "list", "--name", name, "--status", "active", response_type=list)
        matches = [zone for zone in zones if isinstance(zone, dict) and zone.get("name") == name
                   and zone.get("status") == "active"]
        if not matches:
            continue
        if len(matches) != 1:
            raise ReleaseError(f"More than one active Cloudflare zone matches {name}")
        zone = matches[0]
        account = zone.get("account")
        account_id = account.get("id", "") if isinstance(account, dict) else ""
        zone_id = zone.get("id", "")
        if not all(isinstance(value, str) and CLOUDFLARE_ID.fullmatch(value) for value in (account_id, zone_id)):
            raise ReleaseError("Cloudflare did not return the zone and account IDs")
        return account_id, zone_id
    raise ReleaseError(f"No active Cloudflare zone for {host}; check the token's Zone Read permission")


def provision_bucket(account, zone, bucket, host, *, wait_seconds=240):
    info = cloudflare(account, "r2", "buckets", "get", bucket, missing_bucket=True)
    if info is None:
        info = cloudflare(account, "r2", "buckets", "create", "--name", bucket)
        print(f"Created R2 bucket {bucket}", flush=True)
    if info.get("name") != bucket:
        raise ReleaseError("Cloudflare returned an unexpected bucket")

    domains = cloudflare(account, "r2", "buckets", "domains", "custom", "list", "--bucket-name", bucket).get("domains")
    if not isinstance(domains, list) or any(not isinstance(entry, dict) for entry in domains):
        raise ReleaseError("Cloudflare did not return the bucket's custom domains")
    if not any(str(entry.get("domain", "")).lower() == host for entry in domains):
        objects = cloudflare(account, "r2", "objects", "list",
                             "--bucket-name", bucket, "--per-page", "1", response_type=list)
        if objects:
            raise ReleaseError(f"Adding a public hostname exposes the whole bucket; use an empty dedicated bucket for {host}")
        cloudflare(account, "r2", "buckets", "domains", "custom", "create", bucket,
                   "--domain", host, "--zone-id", zone, "--enabled", "--min-tls", "1.2")
        print(f"Requested R2 custom domain {host}", flush=True)

    deadline = time.monotonic() + wait_seconds
    while True:
        domain = cloudflare(account, "r2", "buckets", "domains", "custom", "get", host, "--bucket-name", bucket)
        if str(domain.get("domain", "")).lower() != host or domain.get("zoneId") != zone:
            raise ReleaseError("Cloudflare returned a different custom domain or zone")
        if domain.get("enabled") is not True:
            raise ReleaseError(f"Public access is disabled for {host}; enable it in Cloudflare before publishing")
        status = domain.get("status")
        if not isinstance(status, dict):
            raise ReleaseError("Cloudflare did not return custom domain and TLS status")
        ownership, tls = status.get("ownership"), status.get("ssl")
        if ownership == tls == "active":
            print(f"R2 bucket {bucket} ready at https://{host}", flush=True)
            return
        pending = ("active", "initializing", "pending")
        remaining = deadline - time.monotonic()
        if ownership not in pending or tls not in pending or remaining <= 0:
            raise ReleaseError(f"R2 domain is not ready for HTTPS (ownership={ownership}, TLS={tls}); retry when active")
        time.sleep(min(10, remaining))


def prepare_bucket(host, channel):
    if channel not in ("stable", "dev"):
        raise ReleaseError("Release channel must be stable or dev")
    account, zone = find_zone(host)
    bucket = f"cowplay-{channel}"
    token = cloudflare(account, "accounts", "tokens", "verify")
    token_id = token.get("id", "")
    if token.get("status") != "active" or not isinstance(token_id, str) or not CLOUDFLARE_ID.fullmatch(token_id):
        raise ReleaseError("Cloudflare did not return an active account API token ID")
    provision_bucket(account, zone, bucket, host)
    return account, bucket, token_id


def cloudflare_origin(host, channel):
    account, bucket, token_id = prepare_bucket(host, channel)
    credentials = cloudflare(account, "r2", "temporary-credentials", "create",
                             "--bucket", bucket, "--parent-access-key-id", token_id,
                             "--permission", "object-read-write", "--prefixes", R2_PREFIX, "--ttl-seconds", "1800")
    session = credentials.get("sessionToken")
    if not session:
        raise ReleaseError("Cloudflare did not return a temporary R2 session token")
    auth = r2_credentials(credentials.get("accessKeyId"), credentials.get("secretAccessKey"), session)
    return r2_remote(f"https://{account}.r2.cloudflarestorage.com", bucket, auth)


class Remote:
    def __init__(self, base, auth=""):
        self.base = base
        self.auth = auth

    def transfer(self, key, output, *, source=None, headers=(), accepted=(200,)):
        endpoint = "R2 S3 origin" if self.auth else "public mirror"
        method = "GET" if source is None else "PUT"
        args = [
            "curl", "--disable", "--silent", "--show-error", "--noproxy", "*", "--globoff",
            "--proto", "=https", "--connect-timeout", "10", "--max-time", "180",
            "--max-filesize", str(file_limit(key.rsplit("/", 1)[-1])),
            "--output", str(output), "--write-out",
            "%{http_code}\n%header{etag}\n%header{cf-mitigated}\n%header{cf-ray}\n",
        ]
        if self.auth:
            args.extend(["--config", "-"])
        if source is not None:
            args.extend(["--upload-file", str(source.resolve())])
        for name, value in headers:
            args.extend(["--header", f"{name}: {value}"])
        result = subprocess.run(
            [*args, "--", f"{self.base}/{key}"], input=self.auth, text=True, capture_output=True,
            env=env_without_credentials(),
        )
        if result.returncode != 0:
            raise ReleaseError(f"{endpoint} {method} {key} HTTPS transfer failed (curl {result.returncode})")
        status, etag, mitigation, ray, _ = result.stdout.split("\n", 4)
        status = int(status)
        if status not in accepted:
            detail = f"{endpoint} {method} {key} returned HTTP {status}"
            if mitigation.strip() == "challenge":
                detail += ", Cloudflare challenge"
            if re.fullmatch(r"[0-9a-fA-F]{16}(?:-[A-Z]{3})?", ray.strip()):
                detail += f", Ray ID {ray.strip()}"
            raise ReleaseError(detail)
        return status, etag.strip()

    def get(self, key, output, *, optional=False):
        status, etag = self.transfer(key, output, accepted=(200, 404) if optional else (200,))
        if status == 404:
            return None
        check_file(output)
        return etag

    def put(self, key, source, reply, condition):
        cache = "no-store" if key == LATEST else "public, max-age=86400, immutable"
        content_type = "application/json" if key.endswith(".json") else "application/octet-stream"
        status, _ = self.transfer(
            key, reply, source=source, accepted=(200, 201, 204, 412),
            headers=[condition, ("Cache-Control", cache), ("Content-Type", content_type)],
        )
        return status != 412


def r2_remote(endpoint, bucket, auth):
    if not re.fullmatch(
        r"https://[0-9a-f]{32}(?:\.(?:eu|us|fedramp))?\.r2\.cloudflarestorage\.com/?", endpoint,
    ):
        raise ReleaseError("Use the S3 API endpoint from the R2 dashboard")
    if not BUCKET_NAME.fullmatch(bucket):
        raise ReleaseError("Invalid R2 bucket name")
    return Remote(endpoint.rstrip("/") + "/" + bucket, auth)


def current_catalog(origin, public, work, key, candidate):
    previous = work / "previous.json"
    public_previous = work / "public.json"
    etag = origin.get(LATEST, previous, optional=True)
    public_etag = public.get(LATEST, public_previous, optional=True)
    if (etag is None) != (public_etag is None) or (
        etag is not None and previous.read_bytes() != public_previous.read_bytes()
    ):
        raise ReleaseError("The public host and R2 disagree on the current catalog; check the bucket domain and cache")
    if etag is None:
        return ("If-None-Match", "*")
    old = read_catalog(previous)
    signature = work / CATALOG_SIGNATURE
    origin.get(f"{asset_prefix(old['version'])}/{CATALOG_SIGNATURE}", signature)
    verify_signature(key, previous, signature)
    if old["channel"] != candidate["channel"]:
        raise ReleaseError("The bucket already serves a different release channel")
    if old["version"] == candidate["version"]:
        if previous.read_bytes() != (work / "latest.json").read_bytes():
            raise ReleaseError("The selected version already has a different catalog")
        return None
    if version_number(old["version"]) > version_number(candidate["version"]):
        raise ReleaseError("The bucket already points to a newer release")
    if re.fullmatch(r'"[!-~]+"', etag) is None or '"' in etag[1:-1]:
        raise ReleaseError("The R2 catalog did not return a usable ETag")
    return ("If-Match", etag)


def verify_remote_file(remote, key, scratch, expected):
    remote.get(key, scratch)
    if digest(scratch) != expected:
        raise ReleaseError(f"Remote bytes differ from the signed release: {key}")


def publish(assets, latest, public, key, open_origin):
    with tempfile.TemporaryDirectory(prefix="cowplay-r2-") as temp:
        work = Path(temp)
        check_file(latest)
        catalog_file = work / "latest.json"
        shutil.copyfile(latest, catalog_file)
        catalog = read_catalog(catalog_file)
        version = catalog["version"]
        prefix = asset_prefix(version)
        staged = work / release_tag(version)
        staged.mkdir()
        paths = list(assets.iterdir())
        names = {path.name for path in paths} - {SUMS, SUMS_SIGNATURE}
        if names not in signed_names(version):
            raise ReleaseError("Release directory contains missing or unexpected files")
        for path in paths:
            check_file(path)
            shutil.copyfile(path, staged / path.name)

        hashes = verify_assets(staged, version, key, read_checksums(staged, version, key))
        verify_signature(key, catalog_file, staged / CATALOG_SIGNATURE)
        if hashes[MANIFEST] != catalog["manifest_sha256"]:
            raise ReleaseError("Catalog does not match the signed release manifest")

        origin = open_origin(catalog["channel"])
        condition = current_catalog(origin, public, work, key, catalog)
        reply = work / "reply"
        # Reserve the version with its signed checksum list before writing any attachments.
        for name in [SUMS, *sorted(hashes.keys() - {SUMS})]:
            object_key = f"{prefix}/{name}"
            if not origin.put(object_key, staged / name, reply, ("If-None-Match", "*")):
                verify_remote_file(origin, object_key, work / name, hashes[name])

        for name, expected in hashes.items():
            verify_remote_file(public, f"{prefix}/{name}", work / name, expected)
        if condition is not None and not origin.put(LATEST, catalog_file, reply, condition):
            raise ReleaseError("The R2 catalog changed during publication; re-run to check the current version")
        try:
            verify_remote_file(public, LATEST, work / "public.json", digest(catalog_file))
        except ReleaseError as error:
            if condition is not None:
                raise ReleaseError(f"R2 catalog write succeeded, but public verification failed: {error}") from error
            raise
        return release_tag(version)


def download(public, output, tag, key):
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".cowplay-r2-", dir=output) as temp:
        work = Path(temp)
        catalog = None
        if tag is None:
            latest = work / "latest.json"
            public.get(LATEST, latest)
            catalog = read_catalog(latest)
            version = catalog["version"]
        else:
            version = version_from_tag(tag)
        prefix = asset_prefix(version)
        destination = output / release_tag(version)
        if destination.exists() or destination.is_symlink():
            raise ReleaseError(f"Download directory already exists: {destination}")

        staged = work / "release"
        staged.mkdir()
        if catalog is not None:
            signature = staged / CATALOG_SIGNATURE
            public.get(f"{prefix}/{CATALOG_SIGNATURE}", signature)
            verify_signature(key, latest, signature)
        for name in (SUMS, SUMS_SIGNATURE):
            public.get(f"{prefix}/{name}", staged / name)
        hashes = read_checksums(staged, version, key)
        for name in hashes:
            if catalog is None or name != CATALOG_SIGNATURE:
                public.get(f"{prefix}/{name}", staged / name)
        verify_assets(staged, version, key, hashes)
        if catalog is not None and hashes[MANIFEST] != catalog["manifest_sha256"]:
            raise ReleaseError("Catalog does not match the signed release manifest")
        if destination.exists() or destination.is_symlink():
            raise ReleaseError(f"Download directory already exists: {destination}")
        staged.rename(destination)
        return destination


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    publisher = commands.add_parser(
        "publish", help="Upload a signed release to an existing S3 endpoint",
        epilog="Provide R2_ACCESS_KEY_ID and R2_SECRET_ACCESS_KEY, plus R2_SESSION_TOKEN for temporary credentials.",
    )
    publisher.add_argument("--endpoint", required=True, help="R2 S3 endpoint from the Cloudflare dashboard")
    publisher.add_argument("--bucket", required=True)
    publisher.add_argument("--host", required=True, help="Public HTTPS hostname of the R2 bucket")
    publisher.add_argument("--assets", type=Path, required=True, help="Signed mirror release directory")
    publisher.add_argument("--latest", type=Path, required=True, help="Signed catalog from --mirror-latest")
    commands.add_parser("provision", help="Create the R2 bucket and bind its public hostname using cf")
    release = commands.add_parser("release", help="Provision the R2 target with cf and publish a signed release")
    release.add_argument("--assets", type=Path, required=True, help="Signed mirror release directory")
    release.add_argument("--latest", type=Path, required=True, help="Signed catalog from --mirror-latest")
    downloader = commands.add_parser("download", help="Verify and download the current or specified release")
    downloader.add_argument("--host", required=True, help="Public HTTPS hostname of the R2 bucket or Caddy mirror")
    downloader.add_argument("--output", required=True, type=Path, help="Parent directory for the versioned download")
    downloader.add_argument("--tag", help="Canonical release tag; omit to download latest")
    args = parser.parse_args()

    try:
        if args.command == "provision":
            prepare_bucket(configured_host(), read_json(PACKAGING / "release-policy.json").get("channel"))
            return
        curl = subprocess.run(["curl", "--disable", "--version"],
                              check=True, capture_output=True, text=True, env=env_without_credentials())
        version = re.match(r"curl (\d+)\.(\d+)\.(\d+)", curl.stdout)
        if not version or tuple(map(int, version.groups())) < (8, 4, 0):
            raise ReleaseError("curl 8.4 or newer is required to bound HTTPS downloads")
        key = PACKAGING / PUBLIC_KEY
        if args.command == "release":
            host = configured_host()
            tag = publish(args.assets, args.latest, Remote(public_origin(host)), key,
                          lambda channel: cloudflare_origin(host, channel))
            print("Published and verified:", tag)
        elif args.command == "publish":
            public = Remote(public_origin(args.host))
            auth = r2_credentials(*(os.environ.get(name, "") for name in R2_CREDENTIALS))
            tag = publish(args.assets, args.latest, public, key, lambda _: r2_remote(args.endpoint, args.bucket, auth))
            print("Published and verified:", tag)
        else:
            public = Remote(public_origin(args.host))
            print("Verified download:", download(public, args.output, args.tag, key))
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
