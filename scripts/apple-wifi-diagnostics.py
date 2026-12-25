#!/usr/bin/env python3
"""Read-only discovery diagnostic: no pairing, no media access, no device identifiers."""
import argparse
import ipaddress
import plistlib
import socket
import struct
import time

SERVICE = "_apple-mobdev2._tcp.local"
MULTICAST = ("224.0.0.251", 5353)


def receive_exact(sock, count):
    out = bytearray()
    while len(out) < count:
        part = sock.recv(count - len(out))
        if not part:
            raise EOFError("incomplete response")
        out.extend(part)
    return bytes(out)


def mux_counts():
    with socket.create_connection(("127.0.0.1", 27015), timeout=3) as sock:
        sock.settimeout(3)
        payload = plistlib.dumps(
            {"MessageType": "ListDevices", "ClientVersionString": "iPixly-diagnostics",
             "ProgName": "iPixly", "kLibUSBMuxVersion": 3}, fmt=plistlib.FMT_XML)
        sock.sendall(struct.pack("<IIII", 16 + len(payload), 1, 8, 1) + payload)
        length, version, tag_type, tag = struct.unpack("<IIII", receive_exact(sock, 16))
        if not (16 <= length <= 1048576 and version == 1 and tag_type == 8 and tag == 1):
            raise ValueError("unexpected mux header")
        response = plistlib.loads(receive_exact(sock, length - 16))
        rows = response.get("DeviceList")
        if not isinstance(rows, list):
            raise ValueError("unexpected device list")
        counts = {"USB": 0, "Network": 0, "other": 0}
        for row in rows:
            transport = row.get("Properties", {}).get("ConnectionType")
            counts[transport if transport in ("USB", "Network") else "other"] += 1
        return counts


def dns_name(data, pos):
    visited, labels, end = set(), [], None
    for _ in range(128):
        if pos >= len(data) or pos in visited:
            raise ValueError("invalid DNS name")
        visited.add(pos)
        n = data[pos]
        if n == 0:
            return ".".join(labels), end if end is not None else pos + 1
        if (n & 0xC0) == 0xC0:
            if pos + 1 >= len(data):
                raise ValueError("truncated compression")
            if end is None:
                end = pos + 2
            pos = ((n & 63) << 8) | data[pos + 1]
            continue
        if n > 63 or pos + 1 + n > len(data):
            raise ValueError("invalid label")
        labels.append(data[pos + 1:pos + 1 + n].decode("ascii", errors="replace"))
        pos += n + 1
    raise ValueError("name too long")


def dns_wire(name):
    return b"".join(bytes([len(label)]) + label.encode("ascii") for label in name.split(".")) + b"\0"


def parse_ptrs(data):
    if len(data) < 12:
        return set()
    _, flags, qd, an, ns, ar = struct.unpack_from("!6H", data)
    if not flags & 0x8000 or qd + an + ns + ar > 512:
        return set()
    p, found = 12, set()
    for _ in range(qd):
        _, p = dns_name(data, p)
        p += 4
    for _ in range(an + ns + ar):
        owner, p = dns_name(data, p)
        rtype, _, ttl, length = struct.unpack_from("!HHIH", data, p)
        p += 10
        if p + length > len(data):
            raise ValueError("truncated record")
        if owner.casefold() == SERVICE and rtype == 12 and ttl > 0:
            target, end = dns_name(data, p)
            if end != p + length:
                raise ValueError("malformed PTR")
            found.add(target.casefold())
        p += length
    return found


def mdns_count(local_ip):
    query = struct.pack("!6H", 0, 0, 1, 0, 0, 0) + dns_wire(SERVICE) + struct.pack("!HH", 12, 0x8001)
    seen, received = set(), 0
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind((local_ip, 0))
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(local_ip))
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 255)
        sock.sendto(query, MULTICAST)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and received < 128:
            sock.settimeout(max(0.05, deadline - time.monotonic()))
            try:
                data, _ = sock.recvfrom(65535)
            except socket.timeout:
                break
            received += 1
            try:
                seen.update(parse_ptrs(data))
            except (ValueError, struct.error):
                pass
    return len(seen), received


def self_test():
    target = dns_wire("synthetic." + SERVICE)
    packet = struct.pack("!6H", 0, 0x8400, 0, 1, 0, 0) + dns_wire(SERVICE) + struct.pack("!HHIH", 12, 1, 120, len(target)) + target
    assert parse_ptrs(packet) == {"synthetic." + SERVICE}
    # Compression pointer to service name at byte 12.
    target = b"\x09synthetic\xc0\x0c"
    packet = struct.pack("!6H", 0, 0x8400, 0, 1, 0, 0) + dns_wire(SERVICE) + struct.pack("!HHIH", 12, 1, 120, len(target)) + target
    assert parse_ptrs(packet) == {"synthetic." + SERVICE}
    try:
        dns_name(b"\xc0\x00", 0)
    except ValueError:
        pass
    else:
        raise AssertionError("compression loop accepted")
    print("PASS synthetic DNS-SD parsing and loop rejection")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lan-ip", help="IPv4 of the user's physical LAN interface, not the VPN")
    parser.add_argument("--self-test", action="store_true", help="Run synthetic tests only")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return
    if args.lan_ip:
        ip = ipaddress.IPv4Address(args.lan_ip)
        if not any(ip in ipaddress.IPv4Network(net) for net in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16")):
            parser.error("select a private physical LAN IPv4")
    try:
        print("Apple local service:", mux_counts())
    except Exception as exc:
        print("Apple local service unavailable:", type(exc).__name__)
    if args.lan_ip:
        try:
            count, replies = mdns_count(args.lan_ip)
            print("Apple Bonjour:", count, "advertisements;", replies, "replies")
            print("Advertisement alone does not identify an iPhone or prove trust.")
        except Exception as exc:
            print("Apple Bonjour unavailable:", type(exc).__name__)
    else:
        print("Bonjour not checked: specify the physical LAN IPv4 with --lan-ip.")


if __name__ == "__main__":
    main()
