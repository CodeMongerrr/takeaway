import pathlib
import tempfile
import unittest

import portable_crates as p


class PortableCrates(unittest.TestCase):
    def test_the_real_list_is_clean(self):
        self.assertEqual(p.problems(), [])

    def make(self, tmp, crate_src, listed):
        root = pathlib.Path(tmp)
        (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\n')
        d = root / "crates" / "a"
        (d / "src").mkdir(parents=True)
        (d / "Cargo.toml").write_text('[package]\nname = "a"\n')
        (d / "src" / "lib.rs").write_text(crate_src)
        lst = root / "list.txt"
        lst.write_text(listed)
        return root, lst

    def test_a_macos_cfg_is_refused(self):
        with tempfile.TemporaryDirectory() as t:
            root, lst = self.make(t, '#[cfg(target_os = "macos")]\nfn x() {}\n', "a\n")
            self.assertIn("Apple-only", " ".join(p.problems(root, lst)))

    def test_swift_is_refused(self):
        with tempfile.TemporaryDirectory() as t:
            root, lst = self.make(t, "use swift_rs::swift;\n", "a\n")
            self.assertTrue(p.problems(root, lst))

    def test_unknown_unsorted_and_clean(self):
        with tempfile.TemporaryDirectory() as t:
            root, lst = self.make(t, "pub fn x() {}\n", "a\n")
            self.assertEqual(p.problems(root, lst), [])
            lst.write_text("b\na\n")
            self.assertEqual(len(p.problems(root, lst)), 2)  # unsorted, and b does not exist

    def test_a_new_crate_defaults_to_the_mac(self):
        self.assertNotIn("brand-new-crate", p.listed())


if __name__ == "__main__":
    unittest.main()
