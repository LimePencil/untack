import unittest

from compare_full_models import classify


class FullModelComparisonTests(unittest.TestCase):
    def setUp(self):
        self.entry = {"validity": "ordinary_valid", "sha256": "original"}
        self.result = {"exit_code": 2, "source_sha256": "original", "model_sha256": "model"}

    def test_equal_partial_models_are_accepted(self):
        self.assertEqual(classify(self.entry, self.result, self.result, False), "equal")

    def test_equal_errors_do_not_count_as_valid_model_comparisons(self):
        error = dict(self.result, exit_code=1, model_sha256=None)
        self.assertEqual(classify(self.entry, error, error, False), "failure")

    def test_model_status_and_source_changes_fail(self):
        for changes, expected in [
            ({"model_sha256": "different"}, "changed"),
            ({"exit_code": 0}, "changed"),
            ({"source_sha256": "different"}, "failure"),
            ({"exit_code": None}, "failure"),
        ]:
            with self.subTest(changes=changes):
                self.assertEqual(classify(self.entry, self.result,
                                          dict(self.result, **changes), False), expected)

    def test_locked_and_excluded_inputs_remain_separate(self):
        error = dict(self.result, exit_code=1, model_sha256=None)
        protected = dict(self.entry, validity="password_protected_valid")
        self.assertEqual(classify(protected, error, error, False), "locked")
        self.assertEqual(classify(protected, error, error, True), "failure")
        excluded = dict(self.entry, validity="excluded_malformed")
        self.assertEqual(classify(excluded, error, error, False), "rejected")
        self.assertEqual(classify(excluded, error, self.result, False), "failure")


if __name__ == "__main__":
    unittest.main()
