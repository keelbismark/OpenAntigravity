"""Monitor Google Antigravity upstream releases against tests/upstream-versions.json.

Checks App & IDE download pages, the Antigravity CLI manifest service, and VS Code
extension registries (OpenVSX and Marketplace) using only Python stdlib. Exits
non-zero when drift or fetch errors occur. Run `--self-test` for offline checks.
"""

import argparse
import json
from pathlib import Path
import re
import sys
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
PINS_PATH = ROOT / "tests" / "upstream-versions.json"
DOWNLOAD_PAGE = "https://antigravity.google/download"
CLI_MANIFESTS = "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/"
OPENVSX_API = "https://open-vsx.org/api"
MARKETPLACE_QUERY_URL = "https://marketplace.visualstudio.com/_apis/public/gallery/extensionquery"
USER_AGENT = "open-antigravity-upstream-monitor"
SEMVER = re.compile(r"^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$")
APP_URL_RE = re.compile(r"antigravity-hub/(\d+\.\d+\.\d+)-\d+/")
IDE_URL_RE = re.compile(r"antigravity/stable/(\d+\.\d+\.\d+)-\d+/")


def fetch_text(url, *, data=None, headers=None, timeout=30):
    req_headers = {"User-Agent": USER_AGENT}
    if headers:
        req_headers.update(headers)
    req = urllib.request.Request(url, data=data, headers=req_headers)
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read().decode("utf-8")


def parse_download_page_versions(html):
    app_match = APP_URL_RE.search(html)
    ide_match = IDE_URL_RE.search(html)
    return {
        "app": app_match.group(1) if app_match else None,
        "ide": ide_match.group(1) if ide_match else None,
    }


def parse_openvsx_version(payload_text):
    payload = json.loads(payload_text)
    if not isinstance(payload, dict) or payload.get("error"):
        raise ValueError(f"OpenVSX error: {payload!r}")
    version = payload.get("version")
    if not isinstance(version, str) or not SEMVER.fullmatch(version):
        raise ValueError(f"Invalid OpenVSX version: {version!r}")
    return version


def parse_marketplace_version(extension_id, payload_text):
    data = json.loads(payload_text)
    results = data.get("results") if isinstance(data, dict) else None
    if not isinstance(results, list) or not results:
        raise ValueError("Empty Marketplace results")
    extensions = results[0].get("extensions") if isinstance(results[0], dict) else None
    if not isinstance(extensions, list):
        raise ValueError("Missing Marketplace extension list")
    target = extension_id.lower()
    for ext in extensions:
        if not isinstance(ext, dict):
            continue
        pub = (ext.get("publisher") or {}).get("publisherName", "")
        name = ext.get("extensionName", "")
        if f"{pub}.{name}".lower() != target:
            continue
        versions = ext.get("versions")
        if not isinstance(versions, list) or not versions or not isinstance(versions[0], dict):
            raise ValueError("Marketplace extension has no versions")
        version = versions[0].get("version")
        if not isinstance(version, str) or not SEMVER.fullmatch(version):
            raise ValueError(f"Invalid Marketplace version: {version!r}")
        return version
    raise ValueError(f"Extension {extension_id} missing from Marketplace")


def fetch_openvsx_version(extension_id, reader=fetch_text):
    if "." not in extension_id:
        raise ValueError(f"Invalid extension id: {extension_id!r}")
    pub, name = extension_id.split(".", 1)
    url = f"{OPENVSX_API}/{urllib.parse.quote(pub, safe='')}/{urllib.parse.quote(name, safe='')}"
    return parse_openvsx_version(reader(url, headers={"Accept": "application/json"}))


def fetch_marketplace_version(extension_id, reader=fetch_text):
    body = json.dumps({
        "filters": [{"criteria": [{"filterType": 7, "value": extension_id}]}],
        "flags": 16,
    }).encode("utf-8")
    raw = reader(
        MARKETPLACE_QUERY_URL,
        data=body,
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json;api-version=3.0-preview.1",
        },
    )
    return parse_marketplace_version(extension_id, raw)


def fetch_cli_version(target, reader=fetch_text):
    url = f"{CLI_MANIFESTS}{urllib.parse.quote(target, safe='')}.json"
    payload = json.loads(reader(url, headers={"Accept": "application/json"}))
    version = payload.get("version") if isinstance(payload, dict) else None
    if not isinstance(version, str) or not SEMVER.fullmatch(version):
        raise ValueError(f"Invalid CLI version for {target}: {version!r}")
    return version


def compare_pins(pins, page_fetcher=None, ext_fetchers=None, cli_fetcher=fetch_cli_version):
    changed = []
    errors = []
    current = pins.get("current", {})

    app_expected = (current.get("app") or {}).get("version")
    ide_expected = (current.get("ide") or {}).get("version")
    if app_expected or ide_expected:
        try:
            html = (page_fetcher or (lambda: fetch_text(DOWNLOAD_PAGE)))()
            observed = parse_download_page_versions(html)
            if app_expected and observed["app"] and observed["app"] != app_expected:
                changed.append(f"app: {app_expected} -> {observed['app']}")
            if ide_expected and observed["ide"] and observed["ide"] != ide_expected:
                changed.append(f"ide: {ide_expected} -> {observed['ide']}")
        except Exception as exc:
            errors.append(f"download_page: {exc}")

    ext = current.get("vscode_extension")
    if isinstance(ext, dict):
        ext_id = ext["id"]
        expected = ext["version"]
        sources = ext.get("sources") or ["openvsx", "marketplace"]
        registry = ext_fetchers or {
            "openvsx": fetch_openvsx_version,
            "marketplace": fetch_marketplace_version,
        }
        for source in sources:
            try:
                observed = registry[source](ext_id)
                if observed != expected:
                    changed.append(f"vscode_extension ({source}): {expected} -> {observed}")
            except Exception as exc:
                errors.append(f"vscode_extension ({source}): {exc}")

    cli_pins = current.get("cli", {})
    if isinstance(cli_pins, dict):
        for target, meta in cli_pins.items():
            expected = meta.get("version") if isinstance(meta, dict) else None
            if not expected:
                continue
            try:
                observed = cli_fetcher(target)
                if observed != expected:
                    changed.append(f"cli.{target}: {expected} -> {observed}")
            except Exception as exc:
                errors.append(f"cli.{target}: {exc}")

    return {"has_changes": bool(changed), "changed": changed, "errors": errors}


def run_self_test():
    sample_html = (
        'https://storage.googleapis.com/antigravity-public/antigravity-hub/2.43.0-123/linux-x64/Antigravity.tar.gz '
        'https://edgedl.me.gvt1.com/edgedl/release2/j0qc3/antigravity/stable/2.10.0-456/linux-x64/IDE.tar.gz'
    )
    assert parse_download_page_versions(sample_html) == {"app": "2.43.0", "ide": "2.10.0"}
    assert parse_openvsx_version('{"version":"1.14.0"}') == "1.14.0"
    mk_sample = json.dumps({
        "results": [{
            "extensions": [{
                "publisher": {"publisherName": "google"},
                "extensionName": "google-antigravity",
                "versions": [{"version": "1.14.0"}],
            }]
        }]
    })
    assert parse_marketplace_version("google.google-antigravity", mk_sample) == "1.14.0"
    pins = {
        "current": {
            "app": {"version": "2.43.0"},
            "ide": {"version": "2.10.0"},
            "vscode_extension": {"id": "google.google-antigravity", "version": "1.14.0", "sources": ["openvsx"]},
            "cli": {"linux_amd64": {"version": "1.6.3"}},
        }
    }
    ok_report = compare_pins(
        pins,
        page_fetcher=lambda: sample_html,
        ext_fetchers={"openvsx": lambda _id: "1.14.0"},
        cli_fetcher=lambda _t: "1.6.3",
    )
    assert not ok_report["has_changes"] and not ok_report["errors"]
    drift_report = compare_pins(
        pins,
        page_fetcher=lambda: sample_html.replace("2.43.0", "2.44.0").replace("2.10.0", "2.11.0"),
        ext_fetchers={"openvsx": lambda _id: "1.15.0"},
        cli_fetcher=lambda _t: "1.6.4",
    )
    assert drift_report["has_changes"] and len(drift_report["changed"]) == 4
    print("self-test ok")
    return 0


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--json-out", type=Path)
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    pins = json.loads(PINS_PATH.read_text(encoding="utf-8"))
    report = compare_pins(pins)
    lines = []
    for item in report["changed"]:
        lines.append(f"DRIFT: {item}")
    for err in report["errors"]:
        lines.append(f"ERROR: {err}")
    report["report"] = "\n".join(lines) if lines else "All pinned Antigravity versions match."
    print(report["report"])

    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(report, indent=2), encoding="utf-8")

    return 1 if (report["has_changes"] or report["errors"]) else 0


if __name__ == "__main__":
    sys.exit(main())
