"""Проверки TUN без root и без операций над настоящими интерфейсами."""
import json
from pathlib import Path
import runpy
import tempfile
import unittest


class TunnelTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.index = Path(tmp.name, "ifindex")
        self.mark = Path(tmp.name, "owner")
        self.commands = []
        self.routes = [{"dst": "default"}, {"dst": "192.168.10.0/24"}]
        self.addresses = set()
        self.flags = ["UP", "NO-CARRIER"]
        self.fail_addr = False
        module = runpy.run_path(str(Path(__file__).resolve().parents[2] / "deploy/tun"))
        self.up, self.down = module["up"], module["down"]
        self.ensure = module["ensure"]
        self.up.__globals__.update(INDEX=self.index, MARK=self.mark, ip=self.fake_ip)

    def fake_ip(self, *args):
        if args[:3] == ("-j", "-4", "addr"):
            return json.dumps([{"flags": self.flags, "addr_info": [
                {"local": ip, "prefixlen": int(size)}
                for ip, size in (a.split("/") for a in self.addresses)
            ]}])
        if args[:3] == ("-j", "-4", "route"):
            return json.dumps(self.routes)
        self.commands.append(args)
        if args[:2] == ("tuntap", "add"):
            self.index.write_text("23\n")
        if args[:2] == ("addr", "add"):
            if self.fail_addr:
                raise OSError("address assignment failed")
            self.addresses.add(args[2])
        if args[:2] == ("addr", "del"):
            self.addresses.remove(args[2])
        if args[:2] == ("tuntap", "del"):
            self.addresses.clear()
            self.index.unlink()

    def test_conflicting_routes_never_mutate_network(self):
        for dst in ("10.0.0.0/8", "10.100.10.0/24", "10.100.10.0/28",
                    "10.100.10.2/32", "10.100.10.1", "10.100.10.254/32"):
            with self.subTest(dst=dst), self.assertRaises(SystemExit):
                self.routes = [{"dst": dst}]
                self.up()
        self.assertEqual(self.commands, [])

    def test_ordinary_rooms_can_run_in_parallel(self):
        self.routes.extend([{"dst": "10.10.0.0/28", "dev": "ChillAdapter"},
                            {"dst": "10.10.0.1", "dev": "ChillAdapter"}])
        self.up()
        self.assertEqual(self.addresses, {"10.100.10.1/24"})
        self.down()
        self.assertTrue(all("chillserver0" in cmd for cmd in self.commands))

    def legacy(self):
        self.index.write_text("23\n")
        self.mark.write_text("23\n")
        self.addresses = {"10.10.0.1/24"}

    def test_dev6_migration_preserves_other_adapters(self):
        self.legacy()
        self.routes.append({"dst": "10.10.0.0/28", "dev": "ChillAdapter"})
        self.ensure()
        self.assertEqual(self.addresses, {"10.100.10.1/24"})
        self.assertEqual(self.commands[:2], [
            ("addr", "add", "10.100.10.1/24", "dev", "chillserver0"),
            ("addr", "del", "10.10.0.1/24", "dev", "chillserver0"),
        ])
        self.assertEqual(self.index.read_text(), "23\n")

    def test_dev6_migration_stops_on_conflict_or_active_link(self):
        self.legacy()
        self.flags = ["UP", "LOWER_UP"]
        with self.assertRaises(SystemExit):
            self.ensure()
        self.flags = ["UP", "NO-CARRIER"]
        self.routes.append({"dst": "10.100.10.0/24", "dev": "wg0"})
        with self.assertRaises(SystemExit):
            self.ensure()
        self.assertEqual(self.commands, [])
        self.assertEqual(self.addresses, {"10.10.0.1/24"})

    def test_preexisting_interface_is_untouched(self):
        self.index.write_text("20\n")
        with self.assertRaises(SystemExit):
            self.up()
        with self.assertRaises(SystemExit):
            self.ensure()
        self.down()
        self.assertEqual(self.commands, [])

    def test_on_demand_recovery_leaves_an_existing_adapter_connected(self):
        self.up()
        self.commands.clear()
        self.ensure()
        self.assertEqual(self.commands, [
            ("link", "set", "dev", "chillserver0", "mtu", "1280", "up")
        ])
        self.index.unlink()
        self.ensure()
        self.assertTrue(self.index.is_file())
        self.assertEqual(self.mark.read_text(), self.index.read_text())
        self.assertIn(("addr", "add", "10.100.10.1/24", "dev", "chillserver0"), self.commands)

    def test_partial_setup_rolls_back(self):
        self.fail_addr = True
        with self.assertRaises(OSError):
            self.up()
        self.assertFalse(self.mark.exists())
        self.assertFalse(self.index.exists())

    def test_does_not_remove_replacement_interface(self):
        self.up()
        self.assertIn(("addr", "add", "10.100.10.1/24", "dev", "chillserver0"), self.commands)
        self.assertIn(("link", "set", "dev", "chillserver0", "mtu", "1280", "up"), self.commands)
        self.index.write_text("24\n")
        with self.assertRaises(SystemExit):
            self.ensure()
        with self.assertRaises(SystemExit):
            self.down()
        self.assertTrue(self.index.exists())


if __name__ == "__main__":
    unittest.main()
