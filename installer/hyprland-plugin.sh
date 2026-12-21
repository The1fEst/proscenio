set -euo pipefail

url=$1
name=$2
signature=install-arch
server_pid=
runtime_directory=$(mktemp -d)
trap 'set +e; kill "$server_pid" 2>/dev/null; rm -rf "$runtime_directory"' EXIT
mkdir -p "$runtime_directory/hypr/$signature"
version=$(Hyprland --version-json)
# No Hyprland runs here, and hyprpm add refuses to build unless the running one reports the ABI hash of the headers.
exec {server_output}< <(exec python3 - "$runtime_directory/hypr/$signature/.socket.sock" "$version" <<'PYTHON'
import socket
import sys

path, version = sys.argv[1:]
server = socket.socket(socket.AF_UNIX)
server.bind(path)
server.listen()
print(flush=True)
while True:
    connection, _ = server.accept()
    with connection:
        request = connection.recv(8192)
        if request == b"j/version":
            connection.sendall(version.encode())
        elif request.startswith(b"j/"):
            connection.sendall(b"[]")
PYTHON
)
server_pid=$!
read -r -u "$server_output"
export XDG_RUNTIME_DIR=$runtime_directory HYPRLAND_INSTANCE_SIGNATURE=$signature
hyprpm update </dev/null
hyprpm add "$url" </dev/null
hyprpm enable "$name" </dev/null
