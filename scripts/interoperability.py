#!/usr/bin/env python3
"""Exercise public protocol vectors and private synthetic CLI publication end to end."""

import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid


class Failure(Exception):
    pass


def check(condition, message):
    if not condition:
        raise Failure(message)


class Harness:
    def __init__(self, root, stack):
        self.root = root
        self.stack = stack
        self.env = dict(os.environ)
        for name in list(self.env):
            if name.startswith(("SOUNDSKIP_", "PG")) or name.lower().endswith("_proxy"):
                self.env.pop(name)
        self.env["CARGO_TARGET_DIR"] = str(root / "target")
        self.http = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def run(self, args, *, env=None, cwd=None, ok=True, label=None, timeout=60):
        name = label or Path(args[0]).name
        try:
            result = subprocess.run(
                [str(a) for a in args], cwd=cwd, env=self.env | (env or {}),
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout,
            )
        except subprocess.TimeoutExpired:
            raise Failure(f"{name}: timed out after {timeout}s") from None
        except OSError:
            raise Failure(f"{name}: could not start command") from None
        expected = "zero" if ok else "nonzero"
        check((result.returncode == 0) == ok,
              f"{name}: exit status {result.returncode} (expected {expected})")
        if not ok:
            check(not result.stdout, f"{name}: failure leaked partial output")
        return result.stdout

    def json(self, args, **kwargs):
        output = self.run(args, **kwargs)
        try:
            return json.loads(output)
        except (json.JSONDecodeError, UnicodeDecodeError):
            name = kwargs.get("label") or Path(args[0]).name
            raise Failure(f"{name}: invalid JSON output") from None

    def start(self, args, *, env=None):
        process = subprocess.Popen(
            [str(a) for a in args], env=self.env | (env or {}),
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        self.stack.callback(self.stop, process)
        return process

    @staticmethod
    def stop(process):
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)

    def quiesce(self, process, *, label):
        check(process.poll() is None, f"{label}: writer exited before capture")
        self.stop(process)
        check(process.returncode == 0, f"{label}: writer exit status {process.returncode}")

    def request(self, url, *, body=None, credential=None):
        headers = {}
        if body is not None:
            headers["Content-Type"] = "application/json"
        if credential:
            headers["Authorization"] = "Bearer " + credential
        request = urllib.request.Request(url, data=body, headers=headers)
        try:
            response = self.http.open(request, timeout=2)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            data = response.read((1 << 20) + 1)
            check(len(data) <= 1 << 20, "HTTP response exceeded bound")
            return response.code, data

    def await_status(self, url, status, process):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            check(process.poll() is None, "HTTP service exited")
            try:
                actual, data = self.request(url)
                if actual == status:
                    return data
            except (urllib.error.URLError, TimeoutError, ConnectionError):
                pass
            time.sleep(0.1)
        raise Failure(f"HTTP service did not reach status {status}")


def loopback():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return "127.0.0.1:" + str(sock.getsockname()[1])


def psql_env(dsn):
    parsed = urllib.parse.urlsplit(dsn)
    values = {"host": parsed.hostname or "", "port": str(parsed.port or 5432),
              "user": urllib.parse.unquote(parsed.username or ""),
              "password": urllib.parse.unquote(parsed.password or ""),
              "dbname": urllib.parse.unquote(parsed.path.lstrip("/"))}
    query = dict(urllib.parse.parse_qsl(parsed.query))
    search_path = query.pop("search_path", None)
    values.update(query)
    names = {key: "PG" + key.upper() for key in
             ("host", "port", "user", "password", "sslmode", "sslrootcert", "sslcert", "sslkey",
              "options", "connect_timeout", "application_name", "channel_binding")}
    names["dbname"] = "PGDATABASE"
    check(values.keys() <= names.keys(), "unsupported test database URL parameter")
    env = {names[key]: value for key, value in values.items() if value}
    if search_path:
        check(search_path.startswith("soundskip_interop_") and search_path.isidentifier(),
              "unexpected test schema")
        env["PGOPTIONS"] = env.get("PGOPTIONS", "") + " -c search_path=" + search_path
    env["PGCONNECT_TIMEOUT"] = "5"
    return env


def database(h, local, external):
    if local:
        cluster, sockets = h.root / "postgres", h.root / "socket"
        sockets.mkdir(mode=0o700)
        h.run(["initdb", "-D", cluster, "-A", "trust", "--no-locale", "-U", "soundskip"])
        h.run(["pg_ctl", "-D", cluster, "-l", h.root / "postgres.log", "-o",
               f"-c listen_addresses='' -c unix_socket_directories={sockets}", "-w", "start"])
        h.stack.callback(h.run, ["pg_ctl", "-D", cluster, "-m", "immediate", "-w", "stop"])
        dsn = "postgresql://soundskip@/postgres?" + urllib.parse.urlencode({"host": str(sockets)})
    else:
        dsn = external
    parsed = urllib.parse.urlsplit(dsn)
    check(parsed.scheme in ("postgres", "postgresql"), "test database must use a PostgreSQL URL")
    schema = "soundskip_interop_" + uuid.uuid4().hex
    pg_env = psql_env(dsn)
    h.run(["psql", "-X", "-v", "ON_ERROR_STOP=1", "-c", "CREATE SCHEMA " + schema], env=pg_env)
    h.stack.callback(h.run, ["psql", "-X", "-v", "ON_ERROR_STOP=1", "-c",
                            "DROP SCHEMA " + schema + " CASCADE"], env=pg_env)
    query = urllib.parse.parse_qs(parsed.query, keep_blank_values=True)
    query["search_path"] = [schema]
    query["connect_timeout"] = ["5"]
    return urllib.parse.urlunsplit(parsed._replace(query=urllib.parse.urlencode(query, doseq=True)))


def identity(h, protocol, rust, ctl):
    vectors = json.loads((protocol / "v1/examples/identity.json").read_text())
    for vector in vectors["vectors"]:
        args = ["identity", "--kind", vector["kind"], "--podcast", vector["podcastIdentifier"],
                "--guid", vector["episodeGuid"]]
        expected = {k: vector[k] for k in ("podcastKey", "episodeKey")}
        if "fileHex" in vector:
            file = h.root / "identity.bin"
            file.write_bytes(bytes.fromhex(vector["fileHex"]))
            args += ["--audio", file]
            expected["renditionId"] = vector["renditionId"]
        for binary in (rust, ctl):
            check(h.json([binary, *args]) == expected, "identity vector mismatch: " + vector["name"])
    skipped = 0
    for vector in vectors["invalid"]:
        value = vector["input"]
        args = ["identity"]
        representable = True
        for key, flag in [("kind", "--kind"), ("podcastIdentifier", "--podcast"), ("episodeGuid", "--guid")]:
            if key + "Utf8Hex" in value:
                text = bytes.fromhex(value[key + "Utf8Hex"]).decode("utf-8", "surrogateescape")
            else:
                text = value.get(key)
                if not isinstance(text, str) or "\0" in text:
                    representable = False
                    break
                try:
                    text.encode("utf-8")
                except UnicodeEncodeError:
                    representable = False
                    break
            args += [flag, text]
        if representable:
            for binary in (rust, ctl):
                h.run([binary, *args], ok=False, label="invalid identity: " + vector["name"])
        else:
            skipped += 1
    print(f"identity: {len(vectors['vectors'])} vectors; {skipped} JSON-only invalid inputs not representable in argv", flush=True)


def mp3_vectors(h, protocol, rust):
    vectors = json.loads((protocol / "v1/examples/mp3.json").read_text())
    response = json.loads((protocol / "v1/examples/mp3-response.json").read_text())
    recipe = vectors["recipe"]

    def audio(ids, name):
        file = h.root / (name + ".mp3")
        frames = []
        for frame_id in ids:
            frames.append(bytes.fromhex(recipe["headerHex"]) + bytes(recipe["sideInfoZeroBytes"])
                          + bytes.fromhex(recipe["ancillaryPrefixHex"]) + struct.pack("<I", frame_id)
                          + bytes((17 * frame_id + 29 * j) % 256 for j in range(recipe["fillerLength"])))
        file.write_bytes(b"".join(frames))
        return file

    reference = audio(vectors["reference"]["frameIds"], "reference")
    check(hashlib.sha256(reference.read_bytes()).hexdigest() == vectors["reference"]["sha256"],
          "protocol MP3 recipe digest mismatch")
    key = response["episodeKey"]
    marked = h.json([rust, "mark", reference, "--episode", key, "--version", "1",
                     "--start-frame", vectors["reference"]["startFrame"],
                     "--end-frame", vectors["reference"]["endFrame"]])
    check(marked == response, "CLI mark differs from protocol MP3 response")
    annotations = h.root / "annotations.json"
    annotations.write_text(json.dumps(marked))
    cases = []
    for index, case in enumerate(vectors["cases"]):
        file = audio(case["frameIds"], "case-" + str(index))
        document = response | {"segments": case.get("segments", response["segments"])}
        manifest = h.root / "case.json"
        manifest.write_text(json.dumps(document))
        args = [rust, "resolve", file, "--episode", key, "--annotations", manifest]
        if case["outcome"] == "declined":
            h.run(args, ok=False, label=case["name"])
        else:
            result = h.json(args)
            expected = [{"category": "sponsor", "startMs": start, "endMs": end}
                        for start, end in case["resolvedMs"]]
            check(result == {"version": 1, "episodeKey": key, "segments": expected},
                  "MP3 resolution mismatch: " + case["name"])
        if "segments" not in case and case["outcome"] != "declined":
            cases.append((file, case["resolvedMs"]))
    print(f"MP3: CLI mark and {len(vectors['cases'])} protocol resolution cases", flush=True)
    return key, reference, annotations, cases


def roundtrip(h, protocol, rust, ctl, community, sync, dsn, key, reference, annotations, cases):
    db_env = {"SOUNDSKIP_DATABASE_URL": dsn}
    h.run([community, "-admin", "migrate"], env=db_env, label="community migrate")
    admin = h.json([community, "-admin", "bootstrap"], env=db_env, label="community bootstrap")
    published = h.root / "resolved"
    published.mkdir()
    address = loopback()
    origin = "http://" + address
    playback = "/v1/episodes/" + key + "/segments"
    def start_writer(status):
        process = h.start([community, "-publish-dir", published, "-addr", address, "-enable-writes"], env=db_env)
        h.await_status(origin + playback, status, process)
        return process

    writer = start_writer(404)

    def client(command, *args, credential=None, invite=None):
        env = {}
        if credential:
            env["SOUNDSKIP_CREDENTIAL"] = credential
        if invite:
            env["SOUNDSKIP_INVITE"] = invite
        return h.json([ctl, command, "--url", origin, *args], env=env, label="community " + command)

    def drain_publication():
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            pending = h.run(["psql", "-X", "-A", "-t", "-v", "ON_ERROR_STOP=1", "-c",
                             "SELECT count(*) FROM ss_jobs"],
                            env=psql_env(dsn))
            if pending.strip() == b"0":
                return
            time.sleep(0.1)
        raise Failure("publication outbox did not drain")

    def capture_snapshot(label):
        drain_publication()
        # HTTP visibility and an empty outbox can precede release of the source lock.
        h.quiesce(writer, label=label)
        return h.json([sync, "publish", "-source", published, "-root", publication], label=label)

    contributors = []
    for index in range(2):
        invite = h.json([community, "-admin", "invite"], env=db_env)["invite"]
        actor = client("redeem", invite=invite)
        h.run([ctl, "redeem", "--url", origin], env={"SOUNDSKIP_INVITE": invite}, ok=False)
        if index == 0:
            h.run([community, "-admin", "grant", "-contributor", actor["contributorId"], "-trusted"], env=db_env)
        contributors.append(actor)

    invalid = json.loads((protocol / "v1/examples/invalid.json").read_text())
    for index, vector in enumerate(invalid):
        raw = vector["json"].encode("utf-8")
        file = h.root / "invalid.json"
        file.write_bytes(raw)
        h.run([rust, "resolve", reference, "--episode", key, "--annotations", file], ok=False,
              label="Rust invalid document: " + vector["name"])
        h.run([ctl, "submit", "--url", origin, "--document", file, "--idempotency-key", "invalid"],
              env={"SOUNDSKIP_CREDENTIAL": contributors[0]["credential"]}, ok=False,
              label="Go invalid document: " + vector["name"])
        body = b'{"idempotencyKey":"invalid-' + str(index).encode() + b'","document":' + raw + b'}'
        status, _ = h.request(origin + "/v1/community/observations", body=body,
                              credential=contributors[0]["credential"])
        check(status == 400, "HTTP accepted invalid document: " + vector["name"])
    print(f"validation: {len(invalid)} strict invalid documents rejected by Rust, Go CLI, and HTTP", flush=True)

    observations = []
    for index, actor in enumerate(contributors):
        args = ["--document", annotations, "--idempotency-key", "synthetic-" + str(index)]
        observation = client("submit", *args, credential=actor["credential"])
        check(client("submit", *args, credential=actor["credential"]) == observation,
              "idempotent replay changed observation")
        observations.append(observation["observationId"])
        # Publication is asynchronous; an immediate 404 would not prove withholding.
        drain_publication()
        check(h.request(origin + playback)[0] == 404, "insufficient trusted support published coverage")
    h.run([community, "-admin", "grant", "-contributor", contributors[1]["contributorId"], "-trusted"], env=db_env)
    accepted = h.await_status(origin + playback, 200, writer)
    check(json.loads(accepted) == json.loads(annotations.read_bytes()), "published document changed")
    check(client("retrieve", "--episode", key) == json.loads(accepted), "Go retrieval mismatch")

    publication, mirror = h.root / "publication", h.root / "mirror"
    pointer = capture_snapshot("initial snapshot")
    upstream_address, mirror_address = loopback(), loopback()
    upstream = "http://" + upstream_address
    mirror_url = "http://" + mirror_address
    source = h.start([sync, "serve", "-root", publication, "-addr", upstream_address])
    h.await_status(upstream + "/current.json", 200, source)

    def synchronize(expected_status):
        mirrored = h.json([sync, "mirror", "-upstream", upstream, "-root", mirror,
                           "-timeout", "10s", "-attempts", "1"], label="mirror update")
        check(mirrored == pointer, "mirror pointer differs from publisher")
        h.await_status(mirror_url + playback, expected_status, reader)

    h.json([sync, "mirror", "-upstream", upstream, "-root", mirror, "-timeout", "10s", "-attempts", "1"],
           label="initial mirror")
    reader = h.start([sync, "serve", "-root", mirror, "-addr", mirror_address])
    h.await_status(mirror_url + playback, 200, reader)

    def resolve_mirror():
        status, data = h.request(mirror_url + playback)
        check(status == 200 and data == accepted, "mirror changed public bytes")
        file = h.root / "mirror-document.json"
        file.write_bytes(data)
        for audio, expected in cases:
            result = h.json([rust, "resolve", audio, "--episode", key, "--annotations", file])
            check([[s["startMs"], s["endMs"]] for s in result["segments"]] == expected,
                  "mirror playback resolution mismatch")

    resolve_mirror()
    writer = start_writer(200)
    transitions = [("hide", 404), ("restore", 200), ("hide", 404)]
    for index, (action, status) in enumerate(transitions):
        client("moderate", "--observation", observations[0], "--action", action,
               "--reason", "synthetic integration check", credential=admin["credential"])
        h.await_status(origin + playback, status, writer)
        previous = pointer
        pointer = capture_snapshot(f"moderation {index + 1} {action} snapshot")
        check(pointer["revision"] > previous["revision"], "publication revision did not advance")
        changes_url = upstream + "/snapshots/" + pointer["snapshot"] + "/changes.json"
        changes_status, raw_changes = h.request(changes_url)
        check(changes_status == 200, "changes artifact unavailable")
        changes = json.loads(raw_changes)
        check(changes["parent"] == previous["snapshot"], "change parent mismatch")
        check(changes["deletes"] == ([key] if status == 404 else []), "deletion tombstone mismatch")
        synchronize(status)
        if status == 200:
            resolve_mirror()
        if index + 1 < len(transitions):
            writer = start_writer(status)
    h.stop(source)
    check(h.request(mirror_url + playback)[0] == 404, "offline mirror retained removed coverage")
    print("community: invitations, trusted corroboration, replay, publication, mirror playback, hide/restore/hide tombstones", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("sdk", "server", "protocol"):
        parser.add_argument("--" + name, required=True, type=Path, help="explicit checkout path")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--local-postgres", action="store_true", help="create and remove a socket-only throwaway cluster")
    mode.add_argument("--disposable-database", action="store_true", help="opt in to SOUNDSKIP_TEST_DATABASE_URL; never use live data")
    args = parser.parse_args()
    external = os.environ.get("SOUNDSKIP_TEST_DATABASE_URL")
    check(args.local_postgres or bool(external), "SOUNDSKIP_TEST_DATABASE_URL required with disposable-database opt-in")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="soundskip-interop-") as temporary, contextlib.ExitStack() as stack:
        h = Harness(Path(temporary), stack)
        sdk, server, protocol = (getattr(args, name).resolve() for name in ("sdk", "server", "protocol"))
        for name, path in [("sdk", sdk), ("server", server), ("protocol", protocol)]:
            revision = h.run(["git", "-C", path, "rev-parse", "HEAD"]).decode().strip()
            dirty = bool(h.run(["git", "-C", path, "status", "--porcelain"]))
            print(name + ": " + revision + (" (dirty)" if dirty else " (clean)"), flush=True)
        h.run(["cargo", "build", "--locked", "--manifest-path", sdk / "Cargo.toml", "--bin", "soundskip"],
              timeout=600, label="build Rust CLI")
        rust = h.root / "target/debug/soundskip"
        binaries = {}
        for command in ("soundskip-community", "soundskip-ctl", "soundskip-sync"):
            binary = h.root / command
            h.run(["go", "build", "-mod=readonly", "-trimpath", "-o", binary, "./cmd/" + command],
                  cwd=server, timeout=300, label="build " + command)
            binaries[command] = binary
        ctl = binaries["soundskip-ctl"]
        identity(h, protocol, rust, ctl)
        key, reference, annotations, cases = mp3_vectors(h, protocol, rust)
        dsn = database(h, args.local_postgres, external)
        roundtrip(h, protocol, rust, ctl, binaries["soundskip-community"], binaries["soundskip-sync"],
                  dsn, key, reference, annotations, cases)
    print("PASS: synthetic P0-P3 CLI round trip")


if __name__ == "__main__":
    def interrupted(signum, _frame):
        raise Failure("interrupted")

    signal.signal(signal.SIGTERM, interrupted)
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        # Subprocess output and exception details can contain credentials or database URLs.
        message = str(error) if isinstance(error, Failure) else type(error).__name__
        print("FAIL: " + message, file=__import__("sys").stderr)
        raise SystemExit(1)
