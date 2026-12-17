#!/usr/bin/env python3
"""ic.py <savedir> <console line...>: one line to a pd's intercom.

reads <savedir>/api.json for the port and token, sends `<token> 1 <line>`,
prints every reply datagram that comes back within a second and a half.
"""
import json
import socket
import sys
import time

savedir, line = sys.argv[1], " ".join(sys.argv[2:])
api = json.load(open(savedir + "/api.json"))
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.settimeout(1.5)
sock.sendto(f"{api['token']} 1 {line}".encode(), ("127.0.0.1", api["port"]))
end = time.time() + 1.5
try:
    while time.time() < end:
        print(sock.recv(65535).decode(errors="replace").rstrip())
except socket.timeout:
    pass
