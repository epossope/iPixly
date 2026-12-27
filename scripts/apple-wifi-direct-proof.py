#!/usr/bin/env python3
"""Experimental discovery handoff for the Rust pinned TLS read-only probe.

A Bonjour PTR is only a candidate. The probe must match it to the currently
trusted USB iPhone and authenticate the exact device certificate and ID.
No arbitrary LAN scanning, pairing, personal data output, or media calls.
"""
import argparse
import ipaddress
import socket
import struct
import subprocess
import time
from pathlib import Path
import importlib.util
import sys
sys.dont_write_bytecode = True
_spec = importlib.util.spec_from_file_location("apple_wifi_diagnostics", Path(__file__).resolve().with_name("apple-wifi-diagnostics.py"))
_diag = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_diag)
SERVICE, MULTICAST, dns_wire, parse_ptrs = _diag.SERVICE, _diag.MULTICAST, _diag.dns_wire, _diag.parse_ptrs


def lan_peer(local, remote):
    subnet = ipaddress.IPv4Network(f"{local}/24", strict=False)
    remote = ipaddress.IPv4Address(remote)
    return remote in subnet and remote != local and remote not in (subnet.network_address, subnet.broadcast_address)


def discover(local):
    query = struct.pack("!6H", 0, 0, 1, 0, 0, 0) + dns_wire(SERVICE) + struct.pack("!HH", 12, 0x8001)
    candidates = set()
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind((str(local), 0))
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, local.packed)
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 255)
        sock.sendto(query, MULTICAST)
        deadline = time.monotonic() + 5
        for _ in range(128):
            if time.monotonic() >= deadline:
                break
            sock.settimeout(max(.05, deadline - time.monotonic()))
            try:
                data, address = sock.recvfrom(65535)
            except socket.timeout:
                break
            if address[1] != 5353 or not lan_peer(local, address[0]):
                continue
            try:
                for name in parse_ptrs(data):
                    if len(name) <= 512 and name.isascii() and not any(c.isspace() for c in name):
                        candidates.add((name, address[0]))
            except (ValueError, struct.error):
                continue
    return candidates


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lan-ip", required=True, type=ipaddress.IPv4Address)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--services", action="store_true")
    mode.add_argument("--detach", action="store_true")
    args = parser.parse_args()
    lan = args.lan_ip
    if not any(lan in ipaddress.IPv4Network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")):
        parser.error("select a physical RFC1918 LAN interface")
    candidates = discover(lan)
    print("candidate_count:", len(candidates), flush=True)
    if not candidates or len(candidates) > 128:
        print("status=no_bounded_candidates")
        return
    payload = "\n".join(f"{name}\t{ip}" for name, ip in sorted(candidates)).encode("ascii")
    if len(payload) > 16384:
        print("status=bounded_input_exceeded")
        return
    probe = Path(__file__).resolve().parents[1] / "target" / "release" / "ipixly-probe.exe"
    mode = "wifi-direct-detach-test" if args.detach else ("wifi-direct-service-test" if args.services else "wifi-direct-test")
    subprocess.run([str(probe), mode, str(lan)], input=payload, stderr=subprocess.DEVNULL, timeout=230 if args.detach else 35)
    # Rust emits status flags only; never the device or service identifiers.



if __name__ == "__main__":
    main()