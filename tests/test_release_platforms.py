import json
from pathlib import Path
import shutil
import stat
import struct
import tempfile
import unittest
from zipfile import ZipFile, ZipInfo

from tools import release_archive, release_stage
from tools.data_pipeline.pipeline import rollback


ROOT = Path(__file__).resolve().parents[1]
COMMIT = "a" * 40
LINUX_BINARY = "bin/cloudleaf-fcitx5.so"
MAC_BINARY = "bin/Cloudleaf.app/Contents/MacOS/Cloudleaf"


class PlatformReleaseTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="cloudleaf-platform-release-")
        self.addCleanup(directory.cleanup)
        self.parent = Path(directory.name)
        self.host = self.parent / "host"
        release_stage.initialize(self.host)

    def payload(self, name, platform):
        release = self.parent / name
        files = {
            "licenses/LICENSE": ROOT / "LICENSE",
            "licenses/THIRD_PARTY_NOTICES.md": ROOT / "THIRD_PARTY_NOTICES.md",
            "provenance/Cargo.lock": ROOT / "Cargo.lock",
            "resources/config/language-resources.json": release_stage.DICTIONARY_CATALOG,
        }
        catalog = json.loads(release_stage.DICTIONARY_CATALOG.read_bytes())
        for row in catalog["resources"]:
            files["resources/" + row["source_lock"]] = ROOT / row["source_lock"]
            license_file = row["license_id"] + ".txt"
            files["licenses/data/" + license_file] = ROOT / "data/licenses" / license_file
        if platform == "linux-fcitx5":
            files.update({
                "resources/fcitx5/addon/cloudleaf.conf": ROOT / "adapters/linux/addon/cloudleaf.conf",
                "resources/fcitx5/inputmethod/cloudleaf.conf": ROOT / "adapters/linux/inputmethod/cloudleaf.conf",
            })
        else:
            files["bin/Cloudleaf.app/Contents/Info.plist"] = ROOT / "adapters/macos/Info.plist"
        for relative, source in files.items():
            target = release / relative
            target.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(source, target)
        if platform == "linux-fcitx5":
            (release / "licenses/COPYRIGHT-Fcitx5").write_bytes(b"sdk test fixture")
            (release / LINUX_BINARY).parent.mkdir()
            (release / LINUX_BINARY).write_bytes(b"\x7fELF\x02\x01" + b"\0" * 10 + struct.pack("<HH", 3, 62))
        else:
            (release / MAC_BINARY).parent.mkdir()
            (release / MAC_BINARY).write_bytes(struct.pack("<8I", 0xFEEDFACF, 0x100000C, 0, 2, 0, 0, 0, 0))
        release_stage.stamp_dictionaries(release)
        return release

    def test_preflight_distinguishes_external_resources_and_rejects_cross_platform_upgrade(self):
        linux = self.payload("linux", "linux-fcitx5")
        mac = self.payload("mac", "macos-inputmethodkit")
        release_stage.seal(linux, "r41.1", COMMIT, platform="linux-fcitx5")
        release_stage.seal(mac, "r41.2", COMMIT, platform="macos-inputmethodkit")
        before = sorted(self.host.rglob("*"))
        proposal = release_stage.preflight(self.host, linux)
        self.assertEqual(sorted(self.host.rglob("*")), before)
        self.assertEqual(proposal["proposed"]["platform"], "linux-fcitx5")
        self.assertEqual(proposal["product"]["dictionary"], "external")
        self.assertFalse(proposal["product"]["worker_present"])
        self.assertEqual(proposal["signature_status"], "unsigned")
        installed = release_stage.install(self.host, linux)
        with self.assertRaisesRegex(ValueError, "平台"):
            release_stage.preflight(self.host, mac)
        with self.assertRaisesRegex(ValueError, "平台"):
            release_stage.install(self.host, mac)
        self.assertEqual(release_stage.status(self.host)["current"], installed["current"])

    def test_platform_binary_component_rejected_before_manifest_write(self):
        linux = self.payload("linux", "linux-fcitx5")
        plugin = linux / LINUX_BINARY
        correct = plugin.read_bytes()
        plugin.unlink()
        (plugin.parent / "other.txt").write_bytes(b"other tool")
        with self.assertRaisesRegex(ValueError, "缺少.*部件"):
            release_stage.seal(linux, "r41.1", COMMIT, platform="linux-fcitx5")
        plugin.write_bytes(correct[:18] + struct.pack("<H", 183))
        with self.assertRaisesRegex(ValueError, "架构"):
            release_stage.seal(linux, "r41.1", COMMIT, platform="linux-fcitx5")
        self.assertFalse((linux / release_stage.MANIFEST).exists())

    def test_independent_platform_manifest_rejects_missing_components_and_dictionary(self):
        linux = self.payload("linux-product", "linux-fcitx5")
        binary = (linux / LINUX_BINARY).read_bytes()
        for source in (ROOT / "config/offline-models").glob("*-lock.json"):
            target = linux / "resources/config/offline-models" / source.name
            target.parent.mkdir(exist_ok=True)
            shutil.copyfile(source, target)
        for name in ("cloudleaf-translation-worker", "cloudleaf-translation-panel"):
            (linux / "bin" / name).write_bytes(binary)
        with self.assertRaisesRegex(ValueError, "cloudleaf-settings-ui"):
            release_stage.seal(linux, "r42.1", COMMIT, platform="linux-fcitx5", product=True)
        for name in ("cloudleaf-settings-ui", "cloudleaf-clipboard-owner"):
            (linux / "bin" / name).write_bytes(binary)
        for name in ("COPYRIGHT-Wayland-Protocols", "COPYRIGHT-Wlr-Protocols"):
            (linux / "licenses" / name).write_text("SDK 许可夹具", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "基础词库"):
            release_stage.seal(linux, "r42.1", COMMIT, platform="linux-fcitx5", product=True)
        self.assertFalse((linux / release_stage.MANIFEST).exists())

    def test_independent_archive_rejects_unsafe_members_before_extracting_any_file(self):
        archive = self.parent / "unsafe.zip"
        with ZipFile(archive, "w") as zip:
            for name in ("bin/normal", "resources/../bin/not-regular"):
                member = ZipInfo(name)
                member.external_attr = (stat.S_IFREG | 0o755) << 16
                zip.writestr(member, b"bytes")
        output = self.parent / "extracted"
        with self.assertRaisesRegex(ValueError, "路径"):
            release_archive.unpack(archive, output)
        self.assertFalse(output.exists())

    def test_linux_translation_components_require_the_matching_pair(self):
        linux = self.payload("linux", "linux-fcitx5")
        binary = (linux / LINUX_BINARY).read_bytes()
        worker = linux / "bin/cloudleaf-translation-worker"
        worker.write_bytes(binary)
        for source in (ROOT / "config/offline-models").glob("*-lock.json"):
            target = linux / "resources/config/offline-models" / source.name
            target.parent.mkdir(exist_ok=True)
            shutil.copyfile(source, target)
        with self.assertRaisesRegex(ValueError, "cloudleaf-translation-panel"):
            release_stage.seal(linux, "r41.1", COMMIT, platform="linux-fcitx5")
        (worker.parent / "cloudleaf-translation-panel").write_bytes(binary)
        release_stage.seal(linux, "r41.1", COMMIT, platform="linux-fcitx5")
        product = release_stage.preflight(self.host, linux)["product"]
        self.assertTrue(product["worker_present"] and product["broker_present"])

    def test_macos_upgrade_corruption_rollback_and_user_preservation(self):
        first = self.payload("mac-one", "macos-inputmethodkit")
        second = self.payload("mac-two", "macos-inputmethodkit")
        release_stage.seal(first, "r41.1", COMMIT, platform="macos-inputmethodkit")
        release_stage.seal(second, "r41.2", "b" * 40, platform="macos-inputmethodkit")
        user = self.host / "user"
        user.mkdir()
        settings = user / "input-settings.json"
        settings.write_bytes(b"local settings")
        original = release_stage.install(self.host, first)
        upgrade = release_stage.install(self.host, second)
        store = release_stage.managed(self.host)
        (store / "releases" / upgrade["current"]["release"] / MAC_BINARY).write_bytes(b"damaged")
        with self.assertRaisesRegex(ValueError, "身份"):
            release_stage.status(self.host)
        self.assertEqual(rollback(store, verifier=release_stage.verify)["current"], original["current"])
        release_stage.uninstall(self.host)
        destination = self.parent / "new-host"
        release_stage.initialize(destination)
        release_stage.migrate_user(self.host, destination)
        self.assertEqual((destination / "user" / settings.name).read_bytes(), settings.read_bytes())
