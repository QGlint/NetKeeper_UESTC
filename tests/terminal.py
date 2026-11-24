"""Exercise Linux terminal setup and password replacement through a pseudo-terminal."""

import errno
import os
from pathlib import Path
import pty
import select
import signal
import sys
import tempfile
import termios
import time
import tomllib


def interact(binary, config, args, responses, completed, env):
    pid, terminal = pty.fork()
    if pid == 0:
        os.execve(binary, [binary, "--config", config, *args], env)
    output = bytearray()
    cursor = 0
    waited = False

    def expect(text):
        nonlocal cursor
        marker = text.encode()
        deadline = time.monotonic() + 10
        while (index := output.find(marker, cursor)) < 0:
            remaining = deadline - time.monotonic()
            assert remaining > 0 and select.select([terminal], [], [], remaining)[0], text
            try:
                chunk = os.read(terminal, 4096)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                chunk = b""
            assert chunk, f"Terminal closed while waiting for {text}"
            output.extend(chunk)
        cursor = index + len(marker)

    try:
        termios.tcsetwinsize(terminal, (24, 100))
        for prompt, answer, secret in responses:
            expect(prompt)
            if secret:
                assert not termios.tcgetattr(terminal)[3] & termios.ECHO
            os.write(terminal, answer.encode() + b"\n")
        expect(completed)
        _, status = os.waitpid(pid, 0)
        waited = True
        assert termios.tcgetattr(terminal)[3] & termios.ECHO
        for _, answer, secret in responses:
            if secret:
                assert answer.encode() not in output
        return os.waitstatus_to_exitcode(status)
    finally:
        if not waited:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(terminal)


def read_config(path):
    with path.open("rb") as config:
        return tomllib.load(config)


def main():
    binary = Path(sys.argv[1]).resolve()
    env = os.environ.copy()
    for name in ("DISPLAY", "WAYLAND_DISPLAY", "SSH_CONNECTION", "SSH_TTY"):
        env.pop(name, None)
    env["TERM"] = "xterm"

    with tempfile.TemporaryDirectory() as directory:
        config = Path(directory) / "config.toml"
        setup = [
            ("网关预设", "2", False),
            ("网卡（回车保留", "", False),
            ("运营商后缀", "", False),
            ("校园网账号", "dummy-user", False),
            ("校园网密码（输入不可见）", "test-first-password", True),
            ("再次输入密码", "test-first-password", True),
        ]
        assert interact(binary, config, ["setup"], setup, "配置已保存", env) == 0
        first = read_config(config)
        assert first["network"]["ac_id"] == 3
        assert first["account"]["username"] == "dummy-user"
        assert first["account"]["password"] == "test-first-password"

        ssh = {**env, "SSH_TTY": "/dev/pts/0", "DISPLAY": ":99"}
        assert interact(binary, config.with_name("ssh.toml"), ["setup"], setup, "配置已保存", ssh) == 0

        update = [
            ("校园网账号", "", False),
            ("校园网密码（输入不可见）", "test-new-password", True),
            ("再次输入密码", "test-new-password", True),
        ]
        assert interact(binary, config, ["credentials"], update, "配置已保存", env) == 0
        second = read_config(config)
        assert second["network"] == first["network"]
        assert second["account"] == {**first["account"], "password": "test-new-password"}

        update[0] = ("校园网账号", "updated-user", False)
        assert interact(binary, config, ["credentials"], update, "配置已保存", env) == 0
        assert read_config(config)["account"]["username"] == "updated-user"

        update[-1] = ("再次输入密码", "test-mismatched-password", True)
        previous = config.read_bytes()
        assert interact(binary, config, ["credentials"], update, "两次输入的密码不一致", env) == 1
        assert config.read_bytes() == previous
        assert config.stat().st_mode & 0o777 == 0o600


if __name__ == "__main__":
    main()
