#!/usr/bin/env python3
"""Exercise the R2 release tool with a local HTTPS object store and synthetic keys."""

import hashlib
import importlib.util
import json
import os
import shutil
import ssl
import subprocess
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch
from urllib.parse import parse_qs, urlsplit


spec = importlib.util.spec_from_file_location("cowplay_r2", Path(__file__).with_name("cowplay-r2.py"))
r2 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(r2)
ACCOUNT = "0" * 32
ZONE = "1" * 32
PARENT_TOKEN_ID = "2" * 32
ACCOUNT_PATH = f"/client/v4/accounts/{ACCOUNT}"
MANAGEMENT = f"{ACCOUNT_PATH}/r2/buckets"
TEMP_CREDENTIALS = f"{ACCOUNT_PATH}/r2/temp-access-credentials"
BUCKET = "cowplay-dev"
ZONE_NAME = "example.com"
HOST = f"updates.{ZONE_NAME}"


class Store(ThreadingHTTPServer):
    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.files = {}
        self.writes = []
        self.public_overrides = {}
        self.origin_overrides = {}
        self.public_reads = []
        self.deny_origin_catalog = False
        self.challenge_public_catalog = False
        self.reject_catalog_write = False
        self.override_after_catalog_write = None
        self.bucket = None
        self.domain = None
        self.cloud_writes = []
        self.zone_queries = []
        self.temporary_requests = []
        self.token_active = True
        self.deny_management = False
        self.lock = threading.Lock()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    signed_prefix = f"/s3/{BUCKET}/"

    def log_message(self, *_):
        pass

    def send(self, status, data=b"", etag=None, headers=()):
        self.send_response(status)
        if etag is not None:
            self.send_header("ETag", etag)
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        if data:
            self.wfile.write(data)

    def is_signed(self):
        authorization = self.headers.get("Authorization", "")
        key, token = ("temporary-id", "temporary-token") if self.server.temporary_requests else (
            "synthetic-id", "synthetic-token"
        )
        return (
            authorization.startswith(f"AWS4-HMAC-SHA256 Credential={key}/")
            and "/auto/s3/aws4_request" in authorization
            and self.headers.get("x-amz-security-token") == token
        )

    def do_GET(self):
        if self.path.startswith("/client/v4/"):
            self.manage()
            return
        signed = self.path.startswith(self.signed_prefix)
        if signed != self.is_signed():
            self.send(403)
            return
        key = self.path.removeprefix(self.signed_prefix) if signed else self.path.removeprefix("/")
        if not signed:
            self.server.public_reads.append(key)
        if key == r2.LATEST:
            if signed and self.server.deny_origin_catalog:
                self.send(403, b"synthetic private error body")
                return
            if not signed and self.server.challenge_public_catalog:
                self.send(403, b"synthetic private error body",
                          headers=(("cf-mitigated", "challenge"), ("cf-ray", "0123456789abcdef-SIN")))
                return
        with self.server.lock:
            overrides = self.server.origin_overrides if signed else self.server.public_overrides
            value = overrides.get(key, self.server.files.get(key))
        self.send(404) if value is None else self.send(200, *value)

    def do_POST(self):
        self.manage()

    def manage(self):
        if self.headers.get("Authorization") != "Bearer synthetic-api-token" or self.server.deny_management:
            self.api_response(403, code=10000)
            return
        target = self.path.removeprefix(MANAGEMENT)
        if self.command == "GET":
            if self.path.startswith("/client/v4/zones?"):
                query = parse_qs(urlsplit(self.path).query)
                if query.get("status") != ["active"] or len(query.get("name", [])) != 1:
                    self.api_response(400)
                    return
                name = query["name"][0]
                self.server.zone_queries.append(name)
                self.api_response(200, [{
                    "name": ZONE_NAME, "id": ZONE, "account": {"id": ACCOUNT}, "status": "active",
                }] if name == ZONE_NAME else [])
            elif self.path == f"{ACCOUNT_PATH}/tokens/verify":
                self.api_response(200, {
                    "id": PARENT_TOKEN_ID, "status": "active" if self.server.token_active else "disabled",
                })
            elif target == f"/{BUCKET}":
                if self.server.bucket is None:
                    self.api_response(404, code=10006)
                else:
                    self.api_response(200, self.server.bucket)
            elif target == f"/{BUCKET}/domains/custom":
                self.api_response(200, {"domains": [self.server.domain] if self.server.domain else []})
            elif target == f"/{BUCKET}/objects?per_page=1":
                self.api_response(200, [{"key": key} for key in list(self.server.files)[:1]])
            elif target == f"/{BUCKET}/domains/custom/{HOST}" and self.server.domain is not None:
                self.api_response(200, self.server.domain)
            else:
                self.api_response(404)
            return
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == TEMP_CREDENTIALS:
            if self.server.bucket is None or data != {
                "bucket": BUCKET, "parentAccessKeyId": PARENT_TOKEN_ID, "prefixes": ["cowplay/"],
                "permission": "object-read-write", "ttlSeconds": 1800,
            }:
                self.api_response(400)
                return
            self.server.temporary_requests.append(data)
            self.api_response(200, {
                "accessKeyId": "temporary-id", "secretAccessKey": "temporary-secret",
                "sessionToken": "temporary-token",
            })
            return
        if target == "" and data.get("name") == BUCKET:
            self.server.bucket = data
        elif target == f"/{BUCKET}/domains/custom" and data == {
            "domain": HOST, "zoneId": ZONE, "enabled": True, "minTLS": "1.2",
        }:
            self.server.domain = data | {"status": {"ownership": "active", "ssl": "active"}}
        else:
            self.api_response(400)
            return
        self.server.cloud_writes.append((target, data))
        self.api_response(200, data)

    def api_response(self, status, result=None, code=None):
        data = json.dumps({
            "success": status == 200, "result": result,
            "errors": [{"code": code, "message": "Synthetic Cloudflare response"}] if code else [],
            "messages": [],
        }).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_PUT(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        if not self.path.startswith(self.signed_prefix) or not self.is_signed():
            self.send(403)
            return
        key = self.path.removeprefix(self.signed_prefix)
        with self.server.lock:
            previous = self.server.files.get(key)
            absent = self.headers.get("If-None-Match") == "*"
            etag = self.headers.get("If-Match")
            if (
                (not absent and etag is None) or (absent and previous is not None)
                or (etag is not None and (previous is None or previous[1] != etag))
                or (key == r2.LATEST and self.server.reject_catalog_write)
            ):
                self.send(412)
                return
            self.server.files[key] = (data, '"' + hashlib.sha256(data).hexdigest() + '"')
            self.server.writes.append((key, self.headers["Cache-Control"], etag))
            if key == r2.LATEST and self.server.override_after_catalog_write is not None:
                self.server.origin_overrides[key] = self.server.override_after_catalog_write
        self.send(200)


class ReleaseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix="cowplay-r2-test-")
        cls.addClassCleanup(temp.cleanup)
        fixture = Path(temp.name)
        cls.private = fixture / "test.key"
        cls.certificate = fixture / "ca.crt"
        cls.key = fixture / r2.PUBLIC_KEY
        openssl(
            "req", "-new", "-x509", "-nodes", "-newkey", "rsa:2048", "-days", "1",
            "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
            "-addext", "basicConstraints=critical,CA:TRUE",
            "-keyout", cls.private, "-out", cls.certificate,
        )
        openssl("pkey", "-in", cls.private, "-pubout", "-out", cls.key)

    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="cowplay-r2-case-")
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        self.store = Store()
        self.addCleanup(self.store.server_close)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(self.certificate, self.private)
        self.store.socket = tls.wrap_socket(self.store.socket, server_side=True)
        thread = threading.Thread(target=self.store.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(self.store.shutdown)
        env = patch.dict(os.environ, {
            "CURL_CA_BUNDLE": str(self.certificate),
            "R2_ACCESS_KEY_ID": "synthetic-id",
            "R2_SECRET_ACCESS_KEY": "synthetic-secret",
            "R2_SESSION_TOKEN": "synthetic-token",
        })
        env.start()
        self.addCleanup(env.stop)
        base = r2.public_origin(f"localhost:{self.store.server_port}")
        self.public = r2.Remote(base)

    def sign(self, file, signature):
        openssl("dgst", "-sha256", "-sign", self.private, "-out", signature, file)

    def bundle(self, version, channel="dev"):
        bundle = self.directory / f"{version}-{channel}"
        assets = bundle / "assets"
        assets.mkdir(parents=True)
        (assets / r2.PUBLIC_KEY).write_bytes(self.key.read_bytes())
        (assets / r2.INDEX).write_bytes(b"synthetic package index")
        packages = []
        for name, arch, filename in r2.package_specs(version):
            package = assets / filename
            package.write_text(f"synthetic {name} APK {version}\n")
            packages.append(dict(name=name, arch=arch, file=filename, size=package.stat().st_size, sha256=r2.digest(package)))
        tag = r2.release_tag(version)
        manifest = assets / r2.MANIFEST
        manifest.write_text(json.dumps(dict(
            schema=1, repository="helloworlde/cowplay", tag=tag, version=version,
            platform="openwrt-apk", arch="aarch64_generic", openwrt_releases=["25.12.6"], upgrade_from=[], packages=packages,
        )))
        self.sign(manifest, assets / r2.MANIFEST_SIGNATURE)
        latest = bundle / "latest.json"
        prefix = "/" + r2.asset_prefix(version)
        latest.write_text(json.dumps(dict(
            version=version, channel=channel, manifest=f"{prefix}/{r2.MANIFEST}",
            signature=f"{prefix}/{r2.MANIFEST_SIGNATURE}", manifest_sha256=r2.digest(manifest),
            apk_index=f"{prefix}/{r2.INDEX}", checksums=f"{prefix}/{r2.SUMS}",
        )))
        self.sign(latest, assets / r2.CATALOG_SIGNATURE)
        self.sign_checksums(assets)
        return assets, latest

    def sign_checksums(self, assets):
        sums = assets / r2.SUMS
        sums.write_text("".join(
            f"{r2.digest(file)}  {file.name}\n" for file in sorted(assets.iterdir())
            if file.name not in (r2.SUMS, r2.SUMS_SIGNATURE)
        ))
        self.sign(sums, assets / r2.SUMS_SIGNATURE)

    def publish(self, bundle):
        auth = r2.r2_credentials("synthetic-id", "synthetic-secret", "synthetic-token")
        return r2.publish(*bundle, self.key, lambda _: r2.Remote(f"{self.public.base}/s3/{BUCKET}", auth))

    def test_publish_and_download_two_versions_without_changing_old_bytes(self):
        first = self.bundle("0.0.2-r9")
        second = self.bundle("0.0.2-r10")
        self.assertEqual(self.publish(first), "v0.0.2-r9")
        self.assertEqual(self.store.writes[0][0], "cowplay/releases/v0.0.2-r9/SHA256SUMS")
        self.assertEqual(self.store.writes[-1][:2], (r2.LATEST, "no-store"))
        old = self.store.files["cowplay/releases/v0.0.2-r9/cowplay-release.json"]
        first_etag = self.store.files[r2.LATEST][1]
        self.assertEqual(self.publish(second), "v0.0.2-r10")
        self.assertEqual(self.store.writes[-1][2], first_etag)
        self.assertEqual(self.store.files["cowplay/releases/v0.0.2-r9/cowplay-release.json"], old)
        self.assertEqual(self.publish(second), "v0.0.2-r10")
        self.assertEqual(sum(key == r2.LATEST for key, _, _ in self.store.writes), 2)
        output = self.directory / "downloads"
        recent = r2.download(self.public, output, None, self.key)
        previous = r2.download(self.public, output, "v0.0.2-r9", self.key)
        for original, result in ((second[0], recent), (first[0], previous)):
            self.assertEqual({path.name for path in original.iterdir()}, {path.name for path in result.iterdir()})
            for path in original.iterdir():
                self.assertEqual(path.read_bytes(), (result / path.name).read_bytes())
        with self.assertRaisesRegex(r2.ReleaseError, "newer release"):
            self.publish(first)

    def test_wrong_channel_unsigned_content_and_existing_version_conflict_do_not_advance(self):
        first = self.bundle("0.0.2-r43")
        self.publish(first)
        self.store.writes.clear()
        with self.assertRaisesRegex(r2.ReleaseError, "different release channel"):
            self.publish(self.bundle("0.0.2-r44", "stable"))
        damaged = self.bundle("0.0.2-r45")
        package = damaged[0] / "cowplay-0.0.2-r45-aarch64_generic.apk"
        package.write_bytes(b"changed after signing")
        with self.assertRaisesRegex(r2.ReleaseError, "SHA-256 mismatch"):
            self.publish(damaged)
        self.store.files["cowplay/releases/v0.0.2-r46/SHA256SUMS"] = (b"different existing release", '"existing"')
        with self.assertRaisesRegex(r2.ReleaseError, "Remote bytes differ"):
            self.publish(self.bundle("0.0.2-r46"))
        self.assertEqual(self.store.writes, [])
        self.assertEqual(self.store.files[r2.LATEST][0], first[1].read_bytes())

    def test_origin_readback_must_match_before_and_after_catalog_write(self):
        self.publish(self.bundle("0.0.2-r43"))
        old = self.store.files[r2.LATEST]
        candidate = self.bundle("0.0.2-r44")
        package = "cowplay-0.0.2-r44-aarch64_generic.apk"
        bad = f"{r2.asset_prefix('0.0.2-r44')}/{package}"
        self.store.origin_overrides[bad] = (b"corrupt bytes returned by S3", '"corrupt"')
        with self.assertRaisesRegex(r2.ReleaseError, f"Remote bytes differ.*{package}"):
            self.publish(candidate)
        self.assertEqual(self.store.files[bad][0], (candidate[0] / package).read_bytes())
        self.assertEqual(self.store.files[r2.LATEST], old)
        del self.store.origin_overrides[bad]

        self.store.reject_catalog_write = True
        with self.assertRaisesRegex(r2.ReleaseError, "changed during publication"):
            self.publish(candidate)
        self.assertEqual(self.store.files[r2.LATEST], old)
        self.store.reject_catalog_write = False

        self.store.override_after_catalog_write = old
        with self.assertRaisesRegex(r2.ReleaseError, r"write succeeded\. S3 readback failed"):
            self.publish(candidate)
        self.assertEqual(self.store.files[r2.LATEST][0], candidate[1].read_bytes())
        del self.store.origin_overrides[r2.LATEST]
        write_count = len(self.store.writes)
        self.publish(candidate)
        self.assertEqual(len(self.store.writes), write_count)

    def test_unsigned_origin_catalog_blocks_publication(self):
        self.publish(self.bundle("0.0.2-r43"))
        old = self.store.files[r2.LATEST]
        signature = f"{r2.asset_prefix('0.0.2-r43')}/{r2.CATALOG_SIGNATURE}"
        self.store.files[signature] = (b"invalid catalog signature", '"invalid"')
        write_count = len(self.store.writes)
        with self.assertRaisesRegex(r2.ReleaseError, "Signature verification failed: previous.json"):
            self.publish(self.bundle("0.0.2-r44"))
        self.assertEqual(self.store.files[r2.LATEST], old)
        self.assertEqual(len(self.store.writes), write_count)

    def test_download_rejects_corrupt_public_attachment(self):
        self.publish(self.bundle("0.0.2-r44"))
        bad = "cowplay/releases/v0.0.2-r44/cowplay-0.0.2-r44-aarch64_generic.apk"
        self.store.public_overrides[bad] = (b"corrupt public APK", '"corrupt"')
        output = self.directory / "downloads"
        with self.assertRaisesRegex(r2.ReleaseError, "SHA-256 mismatch"):
            r2.download(self.public, output, None, self.key)
        self.assertFalse((output / "v0.0.2-r44").exists())

    def test_manifest_rejected_by_f50_is_rejected_before_upload(self):
        assets, latest = self.bundle("0.0.2-r43")
        manifest = assets / r2.MANIFEST
        data = json.loads(manifest.read_bytes())
        del data["upgrade_from"]
        manifest.write_text(json.dumps(data))
        self.sign(manifest, assets / r2.MANIFEST_SIGNATURE)
        catalog = json.loads(latest.read_bytes())
        catalog["manifest_sha256"] = r2.digest(manifest)
        latest.write_text(json.dumps(catalog))
        self.sign(latest, assets / r2.CATALOG_SIGNATURE)
        self.sign_checksums(assets)
        with self.assertRaisesRegex(r2.ReleaseError, "Signed manifest"):
            self.publish((assets, latest))
        self.assertEqual(self.store.writes, [])

    def test_publish_when_public_catalog_is_challenged(self):
        self.publish(self.bundle("0.0.2-r43"))
        self.store.public_reads.clear()
        self.store.challenge_public_catalog = True

        candidate = self.bundle("0.0.2-r44")
        self.assertEqual(self.publish(candidate), "v0.0.2-r44")
        self.assertEqual(self.store.public_reads, [])
        self.assertEqual(self.store.files[r2.LATEST][0], candidate[1].read_bytes())

        with self.assertRaisesRegex(
            r2.ReleaseError,
            f"public mirror GET {r2.LATEST} returned HTTP 403, Cloudflare challenge, Ray ID 0123456789abcdef-SIN$",
        ):
            r2.download(self.public, self.directory / "downloads", None, self.key)

    def test_origin_catalog_403_stops_publication(self):
        bundle = self.bundle("0.0.2-r44")
        self.store.deny_origin_catalog = True
        with self.assertRaisesRegex(r2.ReleaseError, f"R2 S3 origin GET {r2.LATEST} returned HTTP 403$"):
            self.publish(bundle)
        self.assertEqual(self.store.writes, [])

        self.assertEqual(self.store.public_reads, [])

    @unittest.skipUnless(shutil.which("cf"), "official Cloudflare CLI (cf) required")
    def test_cf_releases_with_one_token_and_reuses_bucket_on_retry(self):
        assets, latest = self.bundle("0.0.2-r43")
        env = {name: value for name, value in os.environ.items() if name not in r2.R2_CREDENTIALS}
        env.update({
            "CLOUDFLARE_API_BASE_URL": f"https://localhost:{self.store.server_port}/client/v4",
            "CLOUDFLARE_API_TOKEN": "synthetic-api-token",
            "NODE_EXTRA_CA_CERTS": str(self.certificate),
            "R2_HOST": HOST,
        })
        provision_bucket = r2.provision_bucket

        def local_origin(endpoint, bucket, auth):
            self.assertEqual(endpoint, f"https://{ACCOUNT}.r2.cloudflarestorage.com")
            self.assertEqual(bucket, BUCKET)
            return r2.Remote(f"{self.public.base}/s3/{bucket}", auth)

        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(r2, "r2_remote", local_origin),
            patch.object(r2, "provision_bucket", lambda *args: provision_bucket(*args, wait_seconds=0)),
        ):
            host = r2.configured_host()

            def publish(bundle=(assets, latest)):
                return r2.publish(*bundle, self.key,
                                  lambda channel: r2.cloudflare_origin(host, channel))

            self.store.deny_management = True
            with self.assertRaisesRegex(r2.ReleaseError, "HTTP 403"):
                publish()
            self.assertEqual(self.store.cloud_writes, [])
            self.store.deny_management = False
            self.store.token_active = False
            with self.assertRaisesRegex(r2.ReleaseError, "active account API token"):
                publish()
            self.assertEqual(self.store.cloud_writes, [])
            self.store.token_active = True
            self.store.bucket = {"name": BUCKET}
            self.store.files["unrelated-fixture.txt"] = (b"fixture", '"fixture"')
            with self.assertRaisesRegex(r2.ReleaseError, "empty dedicated bucket"):
                publish()
            self.assertEqual(self.store.cloud_writes, [])
            self.store.bucket = None
            self.store.files.clear()
            self.store.zone_queries.clear()
            self.store.challenge_public_catalog = True

            self.assertEqual(publish(), "v0.0.2-r43")
            self.assertEqual(self.store.zone_queries, [HOST, ZONE_NAME])
            self.assertEqual([path for path, _ in self.store.cloud_writes], ["", f"/{BUCKET}/domains/custom"])
            self.assertEqual(len(self.store.temporary_requests), 1)
            self.assertEqual(self.store.writes[-1][0], r2.LATEST)
            self.store.writes.clear()
            self.store.cloud_writes.clear()

            self.store.domain["status"]["ssl"] = "initializing"
            with self.assertRaisesRegex(r2.ReleaseError, "TLS=initializing"):
                publish()
            self.assertEqual(len(self.store.temporary_requests), 1)
            self.assertEqual(self.store.writes, [])
            self.store.domain["status"]["ssl"] = "active"
            self.assertEqual(publish(), "v0.0.2-r43")
            self.assertEqual(len(self.store.temporary_requests), 2)
            self.assertEqual(self.store.cloud_writes, [])
            self.assertEqual(self.store.writes, [])

            previous, previous_etag = self.store.files[r2.LATEST]
            self.assertEqual(publish(self.bundle("0.0.2-r44")), "v0.0.2-r44")
            self.assertEqual(len(self.store.temporary_requests), 3)
            self.assertEqual(self.store.writes[-1], (r2.LATEST, "no-store", previous_etag))
            self.assertNotEqual(self.store.files[r2.LATEST][0], previous)
            self.assertEqual(self.store.files["cowplay/releases/v0.0.2-r43/SHA256SUMS"][0],
                             (assets / r2.SUMS).read_bytes())
            self.assertEqual(self.store.public_reads, [])


def openssl(*args):
    subprocess.run(["openssl", *args], check=True, capture_output=True)


if __name__ == "__main__":
    unittest.main()
