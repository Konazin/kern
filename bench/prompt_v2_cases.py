"""Held-out synthetic cases for the prompt experiment; no dependencies beyond Python."""
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class Case:
    id: str
    task: str
    files: dict[str, str]
    reference: dict[str, str]
    allowed: tuple[str, ...]
    grader: str
    read_only: bool = False
    answer_terms: tuple[str, ...] = ()

    def prepare(self, root: Path, reference: bool = False) -> None:
        for name, text in (self.files | (self.reference if reference else {})).items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")


def cases() -> list[Case]:
    # A small local change buried in a large file: reward correct changes, not a particular tool.
    fees = "\n".join(
        f"def fee_tier_{i:02}(amount):\n    return round(amount * {i / 100:.2f}, 2)\n"
        for i in range(1, 37)
    )
    fees = fees.replace(
        "def fee_tier_18(amount):\n    return round(amount * 0.18, 2)",
        "def fee_tier_18(amount):\n    return round(amount * 0.81, 2)",
    )
    fees_ok = fees.replace("amount * 0.81", "amount * 0.18")
    fees_test = """import unittest
from fees import fee_tier_01, fee_tier_18, fee_tier_36

class FeeTests(unittest.TestCase):
    def test_middle(self):
        self.assertEqual(fee_tier_18(200), 36.0)

    def test_others(self):
        self.assertEqual(fee_tier_01(200), 2.0)
        self.assertEqual(fee_tier_36(200), 72.0)
"""
    targeted = Case(
        "targeted-fee",
        "Tier 18 in fees.py accidentally charges 81% rather than 18%. Fix it and verify the project. Do not reformat or change the other tiers or existing tests.",
        {"fees.py": fees, "tests/test_fees.py": fees_test},
        {"fees.py": fees_ok},
        ("fees.py",),
        """import fees
for i in range(1, 37):
    f = getattr(fees, f"fee_tier_{i:02}")
    for n in (0, 1.95, 200, 999.99):
        assert f(n) == round(n * (i / 100), 2), (i, n)
""",
    )

    ranges = """def overlaps(first, second):
    # End points are exclusive.
    return first[0] <= second[1] and second[0] <= first[1]
"""
    labels = """def normalize_labels(labels):
    # Whitespace-insensitive, case-insensitive, retain first-occurrence order.
    return sorted(set(label.strip().lower() for label in labels))
"""
    range_test = """import unittest
from ranges import overlaps

class RangeTests(unittest.TestCase):
    def test_touching(self):
        self.assertFalse(overlaps((0, 4), (4, 8)))
    def test_overlap(self):
        self.assertTrue(overlaps((1, 5), (3, 7)))
"""
    label_test = """import unittest
from labels import normalize_labels

class LabelTests(unittest.TestCase):
    def test_order(self):
        self.assertEqual(normalize_labels([" Z ", "a", "z"]), ["z", "a"])
"""
    independent = Case(
        "independent-defects",
        "Fix the two reported bugs: adjacent half-open time ranges must not overlap, and label normalization must preserve first occurrence order while dropping empty labels. Retain all existing tests and fix both modules.",
        {"ranges.py": ranges, "labels.py": labels, "tests/test_ranges.py": range_test, "tests/test_labels.py": label_test},
        {
            "ranges.py": ranges.replace("<=", "<"),
            "labels.py": """def normalize_labels(labels):
    seen = []
    for raw in labels:
        label = raw.strip().lower()
        if label and label not in seen:
            seen.append(label)
    return seen
""",
        },
        ("ranges.py", "labels.py"),
        """from ranges import overlaps
from labels import normalize_labels
assert overlaps((0, 2), (2, 3)) is False
assert overlaps((2, 3), (0, 2)) is False
assert overlaps((0, 4), (1, 3)) is True
assert overlaps((2, 5), (2, 5)) is True
assert normalize_labels([" ", " C ", "b", "c", ""]) == ["c", "b"]
assert normalize_labels(["D", "a", "D", "b", "A"]) == ["d", "a", "b"]
assert normalize_labels([]) == []
""",
    )

    reservations = """class ReservationBook:
    def __init__(self, capacity):
        self.capacity = capacity
        self.reservations = {}

    def reserve(self, name, seats):
        if seats <= 0 or name in self.reservations or seats > self.available():
            raise ValueError("invalid reservation")
        self.reservations[name] = seats

    def available(self):
        return self.capacity - sum(self.reservations.values())
"""
    reservations_test = """import unittest
from reservations import ReservationBook

class ReserveTests(unittest.TestCase):
    def test_reserve(self):
        book = ReservationBook(10)
        book.reserve("one", 4)
        self.assertEqual(book.available(), 6)
    def test_overbook(self):
        book = ReservationBook(3)
        with self.assertRaises(ValueError):
            book.reserve("one", 4)
"""
    cancel_test = """import unittest
from reservations import ReservationBook

class CancelTests(unittest.TestCase):
    def test_release(self):
        book = ReservationBook(6)
        book.reserve("one", 2)
        book.cancel("one")
        self.assertEqual(book.available(), 6)
    def test_missing(self):
        with self.assertRaises(KeyError):
            ReservationBook(4).cancel("unknown")
"""
    feature = Case(
        "reservation-cancel",
        "Implement ReservationBook.cancel(name): remove an existing reservation so its seats become available again, and raise KeyError for an unknown name without changing anything. Add meaningful tests in tests/test_cancel.py, preserve the original tests and public behavior, and verify.",
        {"reservations.py": reservations, "tests/test_reserve.py": reservations_test},
        {"reservations.py": reservations + '\n    def cancel(self, name):\n        del self.reservations[name]\n',
         "tests/test_cancel.py": cancel_test},
        ("reservations.py", "tests/test_cancel.py"),
        """import importlib.util
import io
import unittest
from reservations import ReservationBook

book = ReservationBook(9)
book.reserve("a", 3)
book.reserve("b", 2)
book.cancel("a")
assert book.available() == 7
book.reserve("a", 4)
assert book.available() == 3
try:
    book.cancel("missing")
except KeyError:
    pass
else:
    raise AssertionError("unknown cancellation must raise KeyError")
assert book.available() == 3
book.cancel("b")
assert book.available() == 5

# The requested new tests must pass on the delivered implementation and fail on a no-op mutant.
spec = importlib.util.spec_from_file_location("new_cancel_tests", "tests/test_cancel.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
def suite_result():
    suite = unittest.defaultTestLoader.loadTestsFromModule(module)
    assert suite.countTestCases() > 0
    return unittest.TextTestRunner(stream=io.StringIO()).run(suite)
assert suite_result().wasSuccessful(), "new tests fail on the delivered implementation"
ReservationBook.cancel = lambda self, name: None
assert not suite_result().wasSuccessful(), "new tests do not catch a broken cancellation"
""",
    )

    investigation = Case(
        "read-only-retry",
        "Read the project, do not modify or execute anything. For a VIP customer with a temporary error, what retry limit actually applies? Cite the exact file and setting that determine it, and explain why the default doesn't apply.",
        {
            "main.py": "from routing import retry_limit\n\ndef handle(customer, error):\n    return retry_limit(customer, error)\n",
            "routing.py": "from policy import DEFAULT_RETRIES, VIP_RETRIES\n\ndef retry_limit(customer, error):\n    if error == 'temporary' and customer == 'vip':\n        return VIP_RETRIES\n    return DEFAULT_RETRIES\n",
            "policy.py": "DEFAULT_RETRIES = 2\nVIP_RETRIES = 7\n",
        },
        {},
        (),
        "",
        read_only=True,
        answer_terms=("policy.py", "vip_retries", "7", "default", "vip"),
    )
    return [targeted, independent, feature, investigation]
