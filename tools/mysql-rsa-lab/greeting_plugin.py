"""Print the authentication plugin named in each lab server's MySQL handshake greeting."""

import socket
import struct

for port in (13309, 13310):
    sock = socket.create_connection(("127.0.0.1", port), timeout=5)
    header = sock.recv(4)
    length = struct.unpack("<I", header[:3] + b"\0")[0]
    payload = b""
    while len(payload) < length:
        payload += sock.recv(length - len(payload))
    index = 1
    end = payload.index(b"\0", index)
    version = payload[index:end].decode()
    index = end + 1 + 4 + 8 + 1
    capabilities_low = struct.unpack("<H", payload[index : index + 2])[0]
    index += 2 + 1 + 2
    index += 2  # capabilities high
    auth_len = payload[index]
    index += 1 + 10
    if capabilities_low & 0x8000:
        index += max(auth_len - 9, 12) + 1
    plugin = payload[index:].split(b"\0")[0].decode()
    print(f"port {port}: server {version}, greeting plugin {plugin}")
    sock.close()
