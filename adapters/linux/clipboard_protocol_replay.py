#!/usr/bin/env python3
"""在隔离 X11、Wayland 或替身进程上复放实际复制代码。"""

import argparse
from contextlib import contextmanager
import json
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
            assert select.select([display_read], [], [], 15)[0], "Xvfb 未启动"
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


def preview_frame(task_id: int, payload: bytes, version: int = 1, total_override: int | None = None) -> bytes:
    total = (16 + len(payload)) if total_override is None else total_override
    return struct.pack(">IIQI", total, version, task_id, len(payload)) + payload


def gtk4_preview(replay, owner, settings_ui, clean):
    xclip_out = ["xclip", "-selection", "clipboard", "-out", "-target", "UTF8_STRING"]
    with x11_session(clean) as (env, display):
        gui_env = env | {"GSETTINGS_BACKEND": "memory"}
        # 1. 预置哨兵剪贴板，证明生产 --clipboard-preview 打开窗口绝不自动复制或改写剪贴板。
        with driver(replay, owner, "x11:" + display, env) as copy:
            sentinel = b"CLOUDLEAF_SENTINEL_UNTOUCHED"
            copy(sentinel, COPIED)
            assert subprocess.run(xclip_out, env=env, capture_output=True, check=True, timeout=5).stdout == sentinel
            with running([str(settings_ui), "--clipboard-preview"], env=gui_env,
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as window:
                window.stdin.write(preview_frame(77, "不应自动复制".encode("utf-8")))
                window.stdin.close()
                time.sleep(0.5)
                assert window.poll() is None, "生产剪贴板预览窗口异常提前退出"
                actual = subprocess.run(xclip_out, env=env, capture_output=True, check=True, timeout=5).stdout
                assert actual == sentinel, f"预览窗口未点击按钮却改写了剪贴板: {actual!r}"
            # 2. 非法协议帧（空、错误版本、task_id=0、内嵌 NUL、非法 UTF-8、超 64 KiB、截断）必须拒绝。
            bad_frames = [
                b"",
                preview_frame(1, b"bad version", version=2),
                preview_frame(0, b"zero task"),
                preview_frame(2, b"nul\x00byte"),
                preview_frame(3, b"\xc0\x80"),
                preview_frame(4, b"x" * 65537),
                preview_frame(5, b"truncated")[:-3],
            ]
            for idx, bad in enumerate(bad_frames):
                proc = subprocess.run([str(settings_ui), "--clipboard-preview"], input=bad,
                                      env=gui_env, capture_output=True, timeout=5)
                assert proc.returncode == 3, (idx, proc.returncode)
            assert subprocess.run(xclip_out, env=env, capture_output=True, check=True, timeout=5).stdout == sentinel

        # 3. 显式点击「复制译文」触发真实 GTK4 GDK Clipboard API，逐字节核对 5 组样本。
        for index, content in enumerate(CASES, start=1):
            expected = content.encode("utf-8")
            with running([str(settings_ui), "--clipboard-preview-verify"], env=gui_env,
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as window:
                window.stdin.write(preview_frame(100 + index, expected))
                window.stdin.close()
                if not select.select([window.stdout], [], [], 8)[0]:
                    window.terminate()
                    _, err = window.communicate(timeout=3)
                    raise AssertionError(f"GTK4 预览未就绪: case {index}, stderr={err.decode('utf-8', 'replace')}")
                marker = window.stdout.readline().strip()
                assert marker == b"preview-copied", (index, marker)
                actual = subprocess.run(xclip_out, env=env, capture_output=True, check=True, timeout=5).stdout
                assert actual == expected, (index, len(actual), len(expected))
    print(f"GTK4 剪贴板预览窗口 {len(CASES)} 组 GDK Clipboard 读回、零自动复制及 7 项非法帧拒绝通过", flush=True)


def fcitx_no_protocol(replay, plugin, configuration, temporary, clean):
    cfg, data = temporary / "config", temporary / "data"
    (cfg / "cloudleaf").mkdir(parents=True)
    shutil.copy2(configuration, cfg / "cloudleaf/language-resources.json")
    data.mkdir()
    local_plugin = temporary / plugin.name
    shutil.copy2(plugin, local_plugin)
    # 模拟 GNOME 46 Wayland 缺失 ext/wlr-data-control 协议：owner 固定回传 'U'。
    fake_owner = temporary / "cloudleaf-clipboard-owner"
    fake_owner.write_text(
        "#!/usr/bin/env python3\n"
        "import sys\n"
        "sys.stdin.buffer.read()\n"
        "sys.stdout.write('U')\n"
        "sys.stdout.flush()\n",
        encoding="utf-8",
    )
    fake_owner.chmod(0o700)
    helper = temporary / "cloudleaf-translation-panel"
    helper.write_text(
        "#!/usr/bin/env python3\n"
        "import json, struct, sys\n"
        "assert sys.argv[1] == '--native-english-definition'\n"
        "stream = sys.stdin.buffer\n"
        "size, = struct.unpack('>I', stream.read(4))\n"
        "q = json.loads(stream.read(size))\n"
        "reply = json.dumps({'version':1,'id':q['id'],'outcome':"
        "{'status':'ready','contents':'隔离释义'}}, ensure_ascii=False).encode()\n"
        "sys.stdout.buffer.write(struct.pack('>I', len(reply)) + reply)\n",
        encoding="utf-8",
    )
    helper.chmod(0o700)
    record_dir = temporary / "preview-records"
    record_dir.mkdir()
    spy_gui = temporary / "cloudleaf-settings-ui"
    spy_gui.write_text(
        "#!/usr/bin/env python3\n"
        "import json, os, pathlib, signal, struct, sys, time\n"
        "assert sys.argv[1:] == ['--clipboard-preview'], sys.argv\n"
        "for k, v in os.environ.items():\n"
        "    assert '隔离释义' not in v, f'译文泄露进环境变量 {k}'\n"
        "data = sys.stdin.buffer.read()\n"
        "total, version, task_id, text_len = struct.unpack('>IIQI', data[:20])\n"
        "body = data[20:]\n"
        "assert version == 1 and task_id > 0 and len(body) == text_len and total == 16 + text_len\n"
        "rec = pathlib.Path(os.environ['CLOUDLEAF_PREVIEW_RECORDS']) / f'{os.getpid()}.json'\n"
        "rec.write_text(json.dumps({'pid': os.getpid(), 'task_id': task_id, 'text': body.decode('utf-8')}, "
        "ensure_ascii=False), encoding='utf-8')\n"
        "signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))\n"
        "time.sleep(30)\n",
        encoding="utf-8",
    )
    spy_gui.chmod(0o700)
    env = clean | {
        "HOME": str(temporary),
        "XDG_CONFIG_HOME": str(cfg),
        "XDG_DATA_HOME": str(data),
        "WAYLAND_DISPLAY": "wayland-no-data-control-fixture",
        "XDG_SESSION_TYPE": "wayland",
        "CLOUDLEAF_PREVIEW_RECORDS": str(record_dir),
    }

    def wait_records(expected_count):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            files = sorted(record_dir.glob("*.json"))
            if len(files) >= expected_count:
                return [json.loads(p.read_text(encoding="utf-8")) for p in files]
            time.sleep(0.05)
        raise AssertionError(f"未收到 {expected_count} 份预览进程记录")

    with running([str(replay), str(local_plugin), "--clipboard-fallback"], env=env,
                 stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        assert select.select([child.stdout], [], [], 32)[0], "NoProtocol 回退未打开首窗"
        assert child.stdout.readline().strip() == b"fallback-opened"
        recs1 = wait_records(1)
        first_pid = recs1[0]["pid"]
        assert recs1[0]["text"] == "隔离释义" and recs1[0]["task_id"] > 0
        assert Path(f"/proc/{first_pid}").exists(), "首预览窗口应存活等待用户点击"

        # 触发第二次复制：单实例替换旧预览窗（首窗已退出，次窗存活）。
        child.stdin.write(b"again\n")
        child.stdin.flush()
        assert select.select([child.stdout], [], [], 10)[0], "第二次回退未完成"
        assert child.stdout.readline().strip() == b"fallback-replaced"
        recs2 = wait_records(2)
        second_pid = [r["pid"] for r in recs2 if r["pid"] != first_pid][0]
        deadline = time.monotonic() + 3
        while Path(f"/proc/{first_pid}").exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        assert not Path(f"/proc/{first_pid}").exists(), "重复复制未回收旧预览窗"
        assert Path(f"/proc/{second_pid}").exists(), "新预览窗未存活"

        # 焦点离开 Fcitx5 后，已验证的预览窗口仍保持存活供用户复制。
        child.stdin.write(b"focus-out\n")
        child.stdin.flush()
        assert select.select([child.stdout], [], [], 10)[0], "失焦回放未完成"
        assert child.stdout.readline().strip() == b"fallback-focus-out"
        assert Path(f"/proc/{second_pid}").exists(), "Fcitx5 失焦错误关闭了已打开的预览窗"

        # 移除预览程序：验证缺失 GTK4 预览窗时给出明确降级提示且不伪造复制成功。
        spy_gui.unlink()
        child.stdin.write(b"missing\n")
        child.stdin.flush()
        output, _ = child.communicate(timeout=14)
        assert child.returncode == 0
        assert b"missing-GUI degradation" in output
    # 退出 Fcitx5 引擎析构后，预览子进程应已被回收，不留孤儿。
    deadline = time.monotonic() + 3
    while Path(f"/proc/{second_pid}").exists() and time.monotonic() < deadline:
        time.sleep(0.05)
    assert not Path(f"/proc/{second_pid}").exists(), "引擎退出后未回收预览进程"
    print("Fcitx5 NoProtocol 回退、私有帧校验、单实例、失焦存活及缺程序降级全部通过", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("replay", type=Path)
    parser.add_argument("owner", type=Path)
    parser.add_argument(
        "protocol",
        choices=("fake", "x11", "wayland", "fcitx-host", "gtk4-preview", "fcitx-no-protocol"),
    )
    parser.add_argument("--plugin", type=Path)
    parser.add_argument("--configuration", type=Path)
    parser.add_argument("--settings-ui", type=Path)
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
        elif args.protocol == "gtk4-preview":
            if not args.settings_ui:
                parser.error("gtk4-preview 需要 --settings-ui")
            gtk4_preview(replay, owner, args.settings_ui.resolve(strict=True), clean)
        elif args.protocol == "fcitx-no-protocol":
            if not (args.plugin and args.configuration):
                parser.error("fcitx-no-protocol 需要 --plugin 和 --configuration")
            fcitx_no_protocol(replay, args.plugin.resolve(strict=True),
                              args.configuration.resolve(strict=True), temporary, clean)
        elif args.plugin and args.configuration:
            fcitx_host(replay, owner, args.plugin.resolve(strict=True),
                       args.configuration.resolve(strict=True), temporary, clean)
        else:
            parser.error("fcitx-host 需要 --plugin 和 --configuration")


if __name__ == "__main__":
    main()
