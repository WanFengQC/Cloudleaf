"""隔离发行包的三平台部件和架构约定。"""

from configparser import ConfigParser, Error as ConfigError
import ctypes
import os
import platform as host_platform
import plistlib
import shutil
import struct
import subprocess
import sys
from xml.parsers.expat import ExpatError


WINDOWS = "windows-tsf"
LINUX = "linux-fcitx5"
MACOS = "macos-inputmethodkit"
ARCHITECTURES = {WINDOWS: "x86_64", LINUX: "x86_64", MACOS: "arm64"}
_WINDOWS_DLL = "bin/cloudleaf_windows_ime.dll"
_LINUX_PLUGIN = "bin/cloudleaf-fcitx5.so"
_LINUX_ADDON = "resources/fcitx5/addon/cloudleaf.conf"
_LINUX_INPUT_METHOD = "resources/fcitx5/inputmethod/cloudleaf.conf"
_MACOS_APP = "bin/Cloudleaf.app/Contents/MacOS/Cloudleaf"
_MACOS_PLIST = "bin/Cloudleaf.app/Contents/Info.plist"
_MACOS_EXECUTABLES = "bin/Cloudleaf.app/Contents/MacOS/"
_WORKERS = {WINDOWS: "bin/cloudleaf-translation-worker.exe",
            LINUX: "bin/cloudleaf-translation-worker",
            MACOS: _MACOS_EXECUTABLES + "cloudleaf-translation-worker"}
_BROKERS = {WINDOWS: "bin/cloudleaf-translation-panel.exe",
            LINUX: "bin/cloudleaf-translation-panel",
            MACOS: _MACOS_EXECUTABLES + "cloudleaf-translation-panel"}
WINDOWS_BINARIES = frozenset({
    _WINDOWS_DLL, _WORKERS[WINDOWS], "bin/cloudleaf-ime.exe", _BROKERS[WINDOWS],
})
_REQUIRED = {
    WINDOWS: WINDOWS_BINARIES,
    LINUX: {_LINUX_PLUGIN, _LINUX_ADDON, _LINUX_INPUT_METHOD, "licenses/COPYRIGHT-Fcitx5"},
    MACOS: {_MACOS_APP, _MACOS_PLIST},
}
_COMMON = {
    "licenses/LICENSE", "licenses/THIRD_PARTY_NOTICES.md",
    "provenance/Cargo.lock", "resources/config/language-resources.json",
    "resources/dictionary-lifecycle.json",
}
_MODEL_LOCKS = {"resources/config/offline-models/opus-source-lock.json",
                "resources/config/offline-models/opus-converted-lock.json"}
_LINUX_SETTINGS = "bin/cloudleaf-settings-ui"
_LINUX_CLIPBOARD = "bin/cloudleaf-clipboard-owner"
_MACOS_SETTINGS = _MACOS_EXECUTABLES + "cloudleaf-settings-ui"
_PRODUCT_HELPERS = {WINDOWS: set(), LINUX: {_LINUX_SETTINGS, _LINUX_CLIPBOARD}, MACOS: {_MACOS_SETTINGS}}
_DEPENDENCIES = {
    WINDOWS: ("TSF",),
    LINUX: ("Fcitx5", "GTK4", "json-glib", "Secret Service", "libsecret",
            "X11 clipboard", "Wayland data control"),
    MACOS: ("InputMethodKit", "AppKit", "Keychain Services"),
}


def dependencies(platform):
    return list(_DEPENDENCIES[platform])


def dependency_status(platform, architecture):
    expected_system = {WINDOWS: "win32", LINUX: "linux", MACOS: "darwin"}[platform]
    machine = {"amd64": "x86_64", "aarch64": "arm64"}.get(
        host_platform.machine().lower(), host_platform.machine().lower()
    )
    if sys.platform != expected_system or machine != architecture:
        return dict.fromkeys(dependencies(platform), "not-run/foreign-platform")

    def library(name):
        try:
            ctypes.CDLL(name)
        except OSError:
            return "unavailable"
        return "present"

    def linux_clipboard(lib, variable):
        status = library(lib)
        if status == "unavailable":
            return status
        return "session-present/protocol-pending" if os.environ.get(variable) else "no-display"

    def session_secret_service():
        tool = shutil.which("gdbus")
        if tool is None or not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
            return "not-run/no-session-probe"
        cmd = [tool, "call", "--session", "--dest", "org.freedesktop.DBus",
               "--object-path", "/org/freedesktop/DBus", "--method",
               "org.freedesktop.DBus.NameHasOwner", "org.freedesktop.secrets"]
        try:
            result = subprocess.run(cmd, timeout=2, capture_output=True, check=True)
        except (OSError, subprocess.SubprocessError):
            return "unavailable"
        return "service-active/unlock-unverified" if result.stdout.strip() == b"(true,)" else "service-not-running"

    if platform == WINDOWS:
        return {"TSF": library("msctf.dll")}
    if platform == LINUX:
        return {
            "Fcitx5": "present" if shutil.which("fcitx5") else "unavailable",
            "GTK4": library("libgtk-4.so.1"),
            "json-glib": library("libjson-glib-1.0.so.0"),
            "Secret Service": session_secret_service(),
            "libsecret": library("libsecret-1.so.0"),
            "X11 clipboard": linux_clipboard("libX11.so.6", "DISPLAY"),
            "Wayland data control": linux_clipboard("libwayland-client.so.0", "WAYLAND_DISPLAY"),
        }
    return {
        "InputMethodKit": library("/System/Library/Frameworks/InputMethodKit.framework/InputMethodKit"),
        "AppKit": library("/System/Library/Frameworks/AppKit.framework/AppKit"),
        "Keychain Services": library("/System/Library/Frameworks/Security.framework/Security"),
    }


def _windows_binary(path, dll=False):
    with path.open("rb") as stream:
        dos = stream.read(64)
        if len(dos) != 64 or dos[:2] != b"MZ":
            return False
        stream.seek(int.from_bytes(dos[60:64], "little"))
        coff = stream.read(24)
        if len(coff) != 24:
            return False
        optional_size = struct.unpack_from("<H", coff, 20)[0]
        optional = stream.read(optional_size)
    # PE32+ 的安全目录指向 Authenticode；开发工件须无签名。
    has_security_directory = len(optional) >= 152 and struct.unpack_from("<I", optional, 108)[0] > 4
    return (
        coff[:4] == b"PE\x00\x00"
        and struct.unpack_from("<H", coff, 4)[0] == 0x8664
        and bool(struct.unpack_from("<H", coff, 22)[0] & 0x2000) == dll
        and has_security_directory and optional[:2] == b"\x0b\x02"
        and optional[144:152] == bytes(8)
    )


def _linux_binary(path, plugin=False):
    with path.open("rb") as stream:
        header = stream.read(20)
    return (
        len(header) == 20 and header[:6] == b"\x7fELF\x02\x01"
        and struct.unpack_from("<H", header, 18)[0] == 62
        and struct.unpack_from("<H", header, 16)[0] in ((3,) if plugin else (2, 3))
    )


def _macos_binary(path, require_unsigned=False):
    # Mach-O 的签名是 LC_CODE_SIGNATURE。只读头部和有界的加载命令。
    with path.open("rb") as stream:
        header = stream.read(32)
        if len(header) != 32:
            return False
        magic, cpu, _, kind, count, size, _, _ = struct.unpack("<8I", header)
        if (magic, cpu, kind) != (0xFEEDFACF, 0x100000C, 2) or size > 1024 * 1024 or count > size // 8:
            return False
        commands = stream.read(size)
    if len(commands) != size:
        return False
    position = 0
    for _ in range(count):
        if position + 8 > size:
            return False
        command, length = struct.unpack_from("<II", commands, position)
        if (require_unsigned and command == 0x1D) or length < 8 or position + length > size:
            return False
        position += length
    return position == size


def _verify_native_descriptors(release, platform):
    try:
        if platform == LINUX:
            addon, method = ConfigParser(interpolation=None), ConfigParser(interpolation=None)
            addon.read_string((release / _LINUX_ADDON).read_text(encoding="utf-8"))
            method.read_string((release / _LINUX_INPUT_METHOD).read_text(encoding="utf-8"))
            valid = (addon.get("Addon", "Library") == "cloudleaf-fcitx5"
                     and addon.get("Addon", "Type") == "SharedLibrary"
                     and method.get("InputMethod", "Addon") == "cloudleaf")
        else:
            with (release / _MACOS_PLIST).open("rb") as stream:
                info = plistlib.load(stream)
            valid = (
                isinstance(info, dict) and info.get("CFBundleExecutable") == "Cloudleaf"
                and info.get("CFBundlePackageType") == "APPL"
                and info.get("CFBundleIdentifier") == "com.wanfengqc.cloudleaf.inputmethod"
                and info.get("InputMethodServerControllerClass") == "CloudleafInputController"
                and info.get("InputMethodConnectionName") == "Cloudleaf_InputMethod_Connection"
            )
    except (ConfigError, plistlib.InvalidFileException, ExpatError, UnicodeError) as error:
        raise ValueError("原生输入法描述文件无效") from error
    if not valid:
        raise ValueError("原生输入法描述与组件不匹配")


def verify_components(release, platform, architecture, files, catalog, *, product=False):
    if not isinstance(platform, str) or platform not in ARCHITECTURES or architecture != ARCHITECTURES[platform]:
        raise ValueError("发行平台或架构无效")
    available = {row["path"]: row for row in files}
    helpers = {_BROKERS[platform], _WORKERS[platform]}
    required = _COMMON | _REQUIRED[platform]
    have_helpers = any(name in available for name in helpers)
    if have_helpers or product:
        required |= _MODEL_LOCKS | helpers
    if product:
        required |= _PRODUCT_HELPERS[platform]
        if platform == LINUX:
            required |= {"licenses/COPYRIGHT-Wayland-Protocols", "licenses/COPYRIGHT-Wlr-Protocols"}
    missing = sorted(name for name in required if name not in available or not available[name]["bytes"])
    if missing:
        raise ValueError("平台包缺少必需部件：" + ", ".join(missing))
    if any(available[name]["bytes"] > 65_536 for name in (_LINUX_ADDON, _LINUX_INPUT_METHOD, _MACOS_PLIST) if name in available):
        raise ValueError("原生输入法描述文件超限")
    for identity in catalog["resources"]:
        source = "resources/" + identity["source_lock"]
        license_file = "licenses/data/" + identity["license_id"] + ".txt"
        if (available.get(source, {}).get("sha256") != identity["source_lock_sha256"]
                or available.get(license_file, {}).get("sha256") != identity["license_sha256"]):
            raise ValueError("平台包缺少固定来源锁或许可字节")
    if platform == WINDOWS:
        valid = all(_windows_binary(release / binary, dll=binary == _WINDOWS_DLL)
                    for binary in WINDOWS_BINARIES)
    elif platform == LINUX:
        valid = (_linux_binary(release / _LINUX_PLUGIN, plugin=True)
                 and (not (have_helpers or product) or all(_linux_binary(release / name) for name in helpers))
                 and (not product or all(_linux_binary(release / name) for name in _PRODUCT_HELPERS[platform])))
    else:
        valid = (_macos_binary(release / _MACOS_APP, require_unsigned=True)
                 and (not (have_helpers or product) or all(_macos_binary(release / name) for name in helpers))
                 and (not product or all(_macos_binary(release / name) for name in _PRODUCT_HELPERS[platform])))
    if not valid:
        raise ValueError("原生组件架构、类型或签名状态不匹配")
    if platform != WINDOWS:
        _verify_native_descriptors(release, platform)


def availability(platform, files, scope):
    paths = {row["path"] for row in files}
    return {
        "dictionary": "bundled-approved" if scope["base_payload"] else "external",
        "broker_present": _BROKERS[platform] in paths,
        "worker_present": _WORKERS[platform] in paths,
        "model_weights": "external",
    }
