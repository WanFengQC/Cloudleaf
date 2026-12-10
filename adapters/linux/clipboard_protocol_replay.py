#!/usr/bin/env python3
"""在隔离 X11、Wayland 或替身进程上复放实际复制代码。"""

import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import select
import shutil
import struct
import subprocess
import tempfile
import time


COPIED, INVALID_TEXT, NO_DISPLAY, NO_PROTOCOL, MISSING_OWNER, FAILED, TIMEOUT = 2, 3, 4, 5, 6, 8, 9
CASES = [
    "云笺剪贴板",
    "Cloudleaf clipboard",
    " 混合 input 😀\n第二行\n",
    "  \n",
    "x" * 65531 + "😊\n",
]


@contextmanager
def running(argv, **kwargs):
    child = subprocess.Popen(argv, **kwargs)
    try:
        yield child
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=3)


@contextmanager
def driver(replay, owner, target, env):
    with running([replay, owner, target], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        def copy(data, expected):
            child.stdin.write(struct.pack("<I", len(data)) + data)
            child.stdin.flush()
            assert select.select([child.stdout], [], [], 5)[0], "未在期限内获得结果"
            reply = child.stdout.readline()
            assert reply == f"{expected}\n".encode(), (expected, reply)
        yield copy
        child.stdin.close()
        assert child.wait(timeout=5) == 0


def fake(replay, temporary, clean):
    receipt = temporary / "pid"
    script = temporary / "fixed-test-owner"
    script.write_text(
        "#!/usr/bin/env python3\n"
        "import os, pathlib, sys, time\n"
        "assert sys.argv[1:] == ['x11', ':87']\n"
        "pathlib.Path(os.environ['CLIP_TEST_PID']).write_text(str(os.getpid()))\n"
        "assert sys.stdin.buffer.read() == '夹😀\\n'.encode()\n"
        "mode = os.environ['CLIP_TEST_CASE']\n"
        "if mode == 'ready':\n"
        "    sys.stdout.write('C')\n"
        "    sys.stdout.flush()\n"
        "if mode != 'failure': time.sleep(20)\n",
        encoding="utf-8",
    )
    script.chmod(0o700)
    clean["CLIP_TEST_PID"] = str(receipt)
    for name, expected in (("ready", COPIED), ("failure", FAILED), ("stall", TIMEOUT)):
        clean["CLIP_TEST_CASE"] = name
        with driver(replay, script, "x11::87", clean) as copy:
            for invalid in (b"", b"NUL\0", b"\xc0\x80", b"\xf4\x90\x80\x80", b"x" * 65537):
                copy(invalid, INVALID_TEXT)
            assert not receipt.exists()
            copy("夹😀\n".encode(), expected)
            assert receipt.is_file(), name
        pid = int(receipt.read_text(encoding="utf-8"))
        assert not Path(f"/proc/{pid}").exists(), "辅助进程未回收"
        receipt.unlink()
    with driver(replay, temporary / "absent", "x11::87", clean) as copy:
        copy(b"missing owner", MISSING_OWNER)
    with driver(replay, script, "", clean) as copy:
        copy(b"no display", NO_DISPLAY)
    print("fake stdin-only、NUL/UTF-8/64KiB、失败、超时及回收通过", flush=True)


def readback(replay, owner, target, command, env, name):
    with driver(replay, owner, target, env) as copy:
        for content in CASES:
            expected = content.encode()
            copy(expected, COPIED)
            actual = subprocess.run(command, env=env, capture_output=True, check=True, timeout=5).stdout
            assert actual == expected, (name, len(actual), len(expected))
    print(f"{name} 系统剪贴板 {len(CASES)} 次逐字节读取一致", flush=True)


@contextmanager
def x11_session(clean):
    display_read, display_write = os.pipe()
    try:
        with running(["Xvfb", "-displayfd", str(display_write), "-screen", "0", "1024x768x24",
                      "-nolisten", "tcp", "-ac"], env=clean, pass_fds=(display_write,)):
            assert select.select([display_read], [], [], 5)[0], "Xvfb 未启动"
            display = ":" + os.read(display_read, 24).strip().decode("ascii")
            yield clean | {"DISPLAY": display}, display
    finally:
        os.close(display_read)
        os.close(display_write)


def x11(replay, owner, clean):
    with x11_session(clean) as (env, display):
        readback(replay, owner, "x11:" + display,
                 ["xclip", "-selection", "clipboard", "-out", "-target", "UTF8_STRING"], env, "X11")


def fcitx_host(replay, owner, plugin, configuration, temporary, clean):
    cfg, data = temporary / "config", temporary / "data"
    (cfg / "cloudleaf").mkdir(parents=True)
    shutil.copy2(configuration, cfg / "cloudleaf/language-resources.json")
    data.mkdir()
    local_plugin = temporary / plugin.name
    shutil.copy2(plugin, local_plugin)
    shutil.copy2(owner, temporary / "cloudleaf-clipboard-owner")
    helper = temporary / "cloudleaf-translation-panel"
    helper.write_text(
        "#!/usr/bin/env python3\n"
        "import json, struct, sys\n"
        "assert sys.argv[1] == '--native-english-definition'\n"
        "stream = sys.stdin.buffer\n"
        "size, = struct.unpack('>I', stream.read(4))\n"
        "q = json.loads(stream.read(size))\n"
        "assert q['version'] == 1 and q['headword'] in ('original', 'changed!')\n"
        "reply = json.dumps({'version':1,'id':q['id'],'outcome':"
        "{'status':'ready','contents':'隔离释义'}}, ensure_ascii=False).encode()\n"
        "sys.stdout.buffer.write(struct.pack('>I', len(reply)) + reply)\n",
        encoding="utf-8",
    )
    helper.chmod(0o700)
    clean = clean | {"HOME": str(temporary), "XDG_CONFIG_HOME": str(cfg), "XDG_DATA_HOME": str(data)}
    with x11_session(clean) as (env, _):
        with running([replay, local_plugin, "--clipboard"], env=env,
                     stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            assert select.select([child.stdout], [], [], 32)[0], "Fcitx5 复制未就绪"
            assert child.stdout.readline().strip() == b"clipboard-ready"
            command = ["xclip", "-selection", "clipboard", "-out", "-target", "UTF8_STRING"]
            actual = subprocess.run(command, env=env, capture_output=True, check=True, timeout=5).stdout
            assert actual == "隔离释义".encode()
            output, _ = child.communicate(b"ok\n", timeout=14)
            assert child.returncode == 0
            assert b"changed selection, sensitive context" in output
    print("Fcitx5 工具菜单与实际 X11 剪贴板、陈旧选区和敏感上下文回放通过", flush=True)


def wayland(replay, owner, temporary, clean):
    config = temporary / "sway.conf"
    config.write_text("xwayland disable\n", encoding="utf-8")
    env = clean | {
        "XDG_RUNTIME_DIR": str(temporary),
        "WLR_BACKENDS": "headless",
        "WLR_RENDERER": "pixman",
        "WLR_LIBINPUT_NO_DEVICES": "1",
    }
    log = temporary / "sway.log"
    with log.open("w+b") as output:
        with running(["sway", "-c", config, "-d"], env=env, stdout=output, stderr=output) as compositor:
            deadline = time.monotonic() + 8
            displays = []
            while compositor.poll() is None and time.monotonic() < deadline:
                displays = [path.name for path in temporary.glob("wayland-*") if path.is_socket()]
                if displays:
                    break
                time.sleep(0.05)
            if len(displays) != 1:
                output.seek(0)
                raise RuntimeError(output.read().decode(errors="replace"))
            env["WAYLAND_DISPLAY"] = displays[0]
            readback(replay, owner, "wayland:" + displays[0],
                     ["wl-paste", "--no-newline", "--type", "text/plain;charset=utf-8"], env, "Wayland")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("replay", type=Path)
    parser.add_argument("owner", type=Path)
    parser.add_argument("protocol", choices=("fake", "x11", "wayland", "fcitx-host"))
    parser.add_argument("--plugin", type=Path)
    parser.add_argument("--configuration", type=Path)
    args = parser.parse_args()
    replay, owner = args.replay.resolve(strict=True), args.owner.resolve(strict=True)
    clean = {key: value for key, value in os.environ.items()
             if key not in {"DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XDG_SESSION_TYPE",
                            "XAUTHORITY", "SWAYSOCK"}}
    with tempfile.TemporaryDirectory(prefix="cloudleaf-clipboard-") as directory:
        temporary = Path(directory)
        if args.protocol == "fake":
            fake(replay, temporary, clean)
        elif args.protocol == "x11":
            x11(replay, owner, clean)
        elif args.protocol == "wayland":
            wayland(replay, owner, temporary, clean)
        elif args.plugin and args.configuration:
            fcitx_host(replay, owner, args.plugin.resolve(strict=True),
                       args.configuration.resolve(strict=True), temporary, clean)
        else:
            parser.error("fcitx-host 需要 --plugin 和 --configuration")


if __name__ == "__main__":
    main()
