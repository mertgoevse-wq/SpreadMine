import unittest

from stratum_probe import Job, double_sha256


class ProofOfWorkTests(unittest.TestCase):
    def test_bitcoin_genesis_hash(self):
        header = bytes.fromhex(
            "01000000"
            + "00" * 32
            + "3ba3edfd7a7b12b27ac72c3e67768f617fc81bc3888a51323a9fb8aa4b1e5e4a"
            + "29ab5f49ffff001d1dac2b7c"
        )
        self.assertEqual(
            double_sha256(header)[::-1].hex(),
            "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f",
        )

    def test_submission_reconstructs_little_endian_header(self):
        job = Job("BTC", "aa" * 8, "01020304", "65010203")
        header = job.header("00000001", "abc")
        self.assertEqual(len(header), 80)
        self.assertEqual(header[:4].hex(), "00000020")
        self.assertEqual(
            header[36:68], double_sha256(bytes.fromhex("aa" * 8 + "0102030400000001"))
        )
        self.assertEqual(header[-12:].hex(), "03020165ffff001dbc0a0000")

    def test_malformed_submission_cannot_be_hashed(self):
        job = Job("BCH", "aa" * 8, "01020304", "65010203")
        for extra_nonce, nonce in [
            ("00", "1"),
            ("00000001", "-1"),
            ("00000001", "1" * 9),
        ]:
            with (
                self.subTest(extra_nonce=extra_nonce, nonce=nonce),
                self.assertRaises(ValueError),
            ):
                job.header(extra_nonce, nonce)
