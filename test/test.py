import socket
import struct

UDP_IP = "127.0.0.1"
UDP_PORT = 20777

with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
    sock.bind((UDP_IP, UDP_PORT))
    print(f"Listening for UDP packets on {UDP_IP}:{UDP_PORT}...")

    while True:
        # Receive up to 1024 bytes per packet
        data, addr = sock.recvfrom(1024)
        
        # Decode bytes to string and print
        message = data.decode("utf-8", errors="replace")
        roomid = data[:128].decode("utf-8", errors="replace")
        data = struct.unpack("<5f", data[-20:])

        print(f"Received from {addr}: {roomid} {data}")