"""Verify ESP32 SHA-256d submissions for local, synthetic Stratum jobs."""

import argparse
import json
import secrets
import socketserver
import struct
import time
from dataclasses import dataclass
from datetime import UTC, datetime
from hashlib import sha256
from pathlib import Path
from threading import Lock

DIFFICULTY = 0.0001
TARGET = (0xFFFF << 208) * 10_000
VERSION = 0x20000000
NBITS = 0x1D00FFFF
WORKERS = {"esp32-btc": "BTC", "esp32-bch": "BCH"}


def double_sha256(data: bytes) -> bytes:
    return sha256(sha256(data).digest()).digest()


@dataclass(frozen=True)
class Job:
    coin: str
    job_id: str
    extra_nonce1: str
    block_time: str

    def notification(self) -> list:
        return [
            self.job_id,
            "00" * 32,
            self.job_id,
            "",
            [],
            f"{VERSION:08x}",
            f"{NBITS:08x}",
            self.block_time,
            True,
        ]

    def header(self, extra_nonce2: str, nonce: str) -> bytes:
        if len(extra_nonce2) != 8 or not 1 <= len(nonce) <= 8:
            raise ValueError("Invalid nonce lengths")
        if any(c not in "0123456789abcdefABCDEF" for c in extra_nonce2 + nonce):
            raise ValueError("Invalid nonce characters")
        merkle_root = double_sha256(
            bytes.fromhex(self.job_id + self.extra_nonce1 + extra_nonce2)
        )
        return (
            struct.pack("<I", VERSION)
            + bytes(32)
            + merkle_root
            + struct.pack("<III", int(self.block_time, 16), NBITS, int(nonce, 16))
        )


class ProofServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def __init__(self, address: tuple[str, int], proof_path: Path):
        self.proof_path = proof_path
        self.lock = Lock()
        self.seen: set[tuple[str, str]] = set()
        super().__init__(address, ProofHandler)

    def record(
        self, worker: str, job: Job, header: bytes, digest: str, peer: str
    ) -> bool:
        key = (worker, digest)
        with self.lock:
            if key in self.seen:
                return False
            self.seen.add(key)
            proof = {
                "utc": datetime.now(UTC).isoformat(),
                "network": "local-test",
                "worker": worker,
                "profile": job.coin,
                "peer": peer,
                "job": job.job_id,
                "header_hex": header.hex(),
                "hash": digest,
                "target": f"{TARGET:064x}",
            }
            line = json.dumps(proof)
            with self.proof_path.open("a", encoding="utf-8") as file:
                file.write(line + "\n")
            print(line, flush=True)
        return True


class ProofHandler(socketserver.StreamRequestHandler):
    server: ProofServer

    def send(self, **message) -> None:
        self.wfile.write(json.dumps(message).encode() + b"\n")

    def handle(self) -> None:
        self.request.settimeout(120)
        extra_nonce1 = secrets.token_hex(4)
        job = None
        worker = None
        try:
            while line := self.rfile.readline(4096):
                request = json.loads(line)
                request_id = request.get("id")
                params = request.get("params", [])
                match request.get("method"):
                    case "mining.subscribe":
                        subscriptions = [
                            ["mining.set_difficulty", extra_nonce1],
                            ["mining.notify", extra_nonce1],
                        ]
                        self.send(
                            id=request_id,
                            result=[subscriptions, extra_nonce1, 4],
                            error=None,
                        )
                    case "mining.authorize":
                        worker = params[0]
                        coin = WORKERS.get(worker)
                        self.send(id=request_id, result=coin is not None, error=None)
                        if coin is not None:
                            job = Job(
                                coin,
                                secrets.token_hex(8),
                                extra_nonce1,
                                f"{int(time.time()):08x}",
                            )
                            self.send(
                                id=None,
                                method="mining.set_difficulty",
                                params=[DIFFICULTY],
                            )
                            self.send(
                                id=None,
                                method="mining.notify",
                                params=job.notification(),
                            )
                    case "mining.submit":
                        success = self.verify(worker, job, params)
                        error = None if success else [23, "Invalid local share", None]
                        self.send(id=request_id, result=success, error=error)
                    case _:
                        self.send(id=request_id, result=None, error=None)
        except (OSError, ValueError, TypeError, IndexError, AttributeError):
            return

    def verify(self, worker: str | None, job: Job | None, params: list) -> bool:
        if worker is None or job is None or len(params) != 5:
            return False
        submission_worker, job_id, extra_nonce2, block_time, nonce = params
        if (submission_worker, job_id, block_time) != (
            worker,
            job.job_id,
            job.block_time,
        ):
            return False
        try:
            header = job.header(extra_nonce2, nonce)
        except (ValueError, TypeError):
            return False
        digest = double_sha256(header)[::-1].hex()
        if int(digest, 16) > TARGET:
            return False
        return self.server.record(worker, job, header, digest, self.client_address[0])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bind", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=3333)
    parser.add_argument("--proof", type=Path, required=True)
    args = parser.parse_args()
    with ProofServer((args.bind, args.port), args.proof) as server:
        print(f"Local Stratum test listening on {args.bind}:{args.port}", flush=True)
        server.serve_forever()
