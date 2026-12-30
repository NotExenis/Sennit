"""Finds the single tests in what a test command printed."""
import re

_GOOD = "ok", "pass", "passed", "✓", "√", "expected failure"
_SKIPPED = "skip", "skipped", "ignored", "xfail", "todo"
_LINES = [
    # unittest -v:  test_a (test_x.Parse.test_a) ... ok        Rust:  test a::b ... FAILED
    re.compile(r"^(?:test )?(?P<name>\S+(?: \([\w.]+\))?) \.\.\. (?P<how>ok|FAILED|FAIL|ERROR|ignored|skipped|expected failure|unexpected success)\b"),
    # pytest -v:  test_x.py::Parse::test_a PASSED
    re.compile(r"^(?P<name>\S+::\S.*?) (?P<how>PASSED|FAILED|ERROR|SKIPPED|XFAIL)\b"),
    # Go -v:  --- FAIL: TestA (0.00s)
    re.compile(r"^\s*--- (?P<how>PASS|FAIL|SKIP): (?P<name>\S+)"),
    # TAP:  not ok 3 - reads days
    re.compile(r"^\s*(?P<how>not ok|ok) \d+ (?:- )?(?P<name>.+)"),
    # Jest, Vitest, Mocha:  ✓ reads days (2 ms)
    re.compile(r"^\s*(?P<how>[✓√✕✗×]) (?P<name>.+?)(?: \(?\d+ ?ms\)?)?$"),
]
# unittest puts the first line of the docstring, and what the test prints, between the name and the result.
_NAMED = re.compile(r"^(?P<name>[A-Za-z_]\w* \([\w.]+\))(?: \.\.\. .*)?$")
_RESULT = re.compile(r"^(?:.* \.\.\. )?(?P<how>ok|FAIL|ERROR|skipped .*|expected failure|unexpected success)$")
# How many tests the command says it ran.
_COUNTS = [
    re.compile(r"^Ran (\d+) tests? in", re.M),
    re.compile(r"^1\.\.(\d+)", re.M),
    re.compile(r"^Tests:.*?(\d+) total", re.M),
    re.compile(r"^\s*Tests .*\((\d+)\)", re.M),
]
_PARTS = [re.compile(r"^=+ (.*) in [\d.:]+m?s.*=+$", re.M), re.compile(r"^test result: \w+\. (.*)", re.M)]
_HEAD = re.compile(r"^(?:=+ ?)?(?:FAIL|ERROR): (\S+)|^_{3,} (\S+) _{3,}$|^---- (\S+) stdout ----$")
_WHY = re.compile(r"^(?:E\s+)?((?:[\w.]*(?:Error|Exception|Exit|Interrupt)\b|assert).*)|^.*panicked at (.*)")


def _full(name):
    return re.sub(r"^(\S+) \(([\w.]+)\)$", lambda p: p[2] if p[2].endswith(p[1]) else f"{p[2]}.{p[1]}", name)


def count(text):
    """How many tests there were, if it says so."""
    for pattern in _COUNTS:
        if pattern.search(text):
            return sum(int(n) for n in pattern.findall(text))
    for pattern in _PARTS:
        if pattern.search(text):
            kinds = r"(\d+) (?:passed|failed|skipped|ignored|xfailed|xpassed)"
            return sum(int(n) for said in pattern.findall(text) for n in re.findall(kinds, said))
    return None


def read(text):
    """(passed, name, why) of each. `passed` is None for a skipped one."""
    found, why, head, named = {}, {}, None, None
    lines = text.splitlines()
    for n, line in enumerate(lines):
        start = _HEAD.match(line)
        if start:
            head = next(filter(None, start.groups())).split(".")[-1]
        reason = _WHY.match(line)
        if head and reason:
            said = reason[1] or (lines[n + 1] if n + 1 < len(lines) else reason[2])
            # Of a test file that cannot be loaded, the reason comes after this.
            if why.get(head, "ImportError: Failed to import").startswith("ImportError: Failed to import"):
                why[head] = said.replace("AssertionError: ", "")
        for pattern in _LINES:
            m = pattern.match(line)
            if m and not (named and _RESULT.match(line) and "(" not in m["name"]):
                how, named = m["how"].lower(), None
                name = _full(m["name"])
                found[name] = None if how in _SKIPPED else how in _GOOD
                break
        else:
            m = _RESULT.match(line) if named else None
            if m:
                how = m["how"].split()[0] if m["how"].startswith("skipped") else m["how"].lower()
                found[named], named = None if how in _SKIPPED else how in _GOOD, None
            elif _NAMED.match(line):
                named = _full(_NAMED.match(line)["name"])
    return [(ok, name, "" if ok else why.get(re.split(r"\.|::", name)[-1], why.get(name, ""))) for name, ok in found.items()]
