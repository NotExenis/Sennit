"""Tools for the agent, asked as Sennit does."""
import concurrent.futures
import typing
import unittest

import sennit_pane
from sennit_pane._tools import Tool, WrongArgument
from tests.program import ProgramTest


class Running(ProgramTest):
    def test_look_does_not_wait_for_a_slow_tool(self):
        app = self.start("""
            import threading
            go = threading.Event()
            pane.show("Before")
            @pane.tool
            def slow():
                pane.show("Working")
                go.wait(20)
                return "waited"
            @pane.tool(background=True)
            def end():
                go.set()
            pane.run()
            """)
        app.wait_for("Before")
        self.assertEqual(list(app.tools()), ["look", "slow", "end"])
        with concurrent.futures.ThreadPoolExecutor() as pool:
            slow = pool.submit(app.call, "slow")
            app.wait_for("Working")
            self.assertEqual(app.call("look").text, "Working")
            self.assertFalse(slow.done())
            app.call("end")
            self.assertEqual(slow.result(20).text, "waited")

    def test_wrong_calls(self):
        app = self.start("""
            @pane.tool
            def add(a: int, b: int = 1):
                return a + b
            pane.run()
            """)
        self.assertEqual(app.call("add", a=2).text, "3")
        with self.assertRaisesRegex(AssertionError, "no tool 'nothing'"):
            app.call("nothing")
        for arguments in ({}, {"a": "x"}, {"a": 1.5}, {"a": True}, {"a": 1, "c": 1}):
            self.assertTrue(app.call("add", **arguments).is_error, arguments)

    def test_what_tools_can_return(self):
        app = self.start("""
            dot = pane.png(1, 1, b"abc")
            @pane.tool
            def give(what: str):
                return {"none": None, "dict": {"a": [1, "ü"]}, "list": [1, 2], "picture": dot,
                        "both": ["text", dot]}[what]
            pane.run()
            """)
        dot = sennit_pane.png(1, 1, b"abc")
        for what, text, pictures in [
            ("none", "Done.", []),
            ("dict", '{"a": [1, "ü"]}', []),
            ("list", "[1, 2]", []),
            ("picture", "", [dot]),
            ("both", "text", [dot]),
        ]:
            self.assertEqual(app.call("give", what=what), (text, pictures, False))
        answer = app.call("give", what="no such")
        self.assertTrue(answer.is_error)
        self.assertIn("KeyError", answer.text)
        self.assertEqual(app.call("look").text, "The pane is empty.")


class Schema(unittest.TestCase):
    def test_from_hints_and_docstring(self):
        def tool(
            days: typing.Annotated[int, "how many"],
            part: float = 0.5,
            names: typing.List[str] = (),
            side: typing.Literal["buy", "sell"] = "buy",
            limit: typing.Optional[int] = None,
            anything=None,
        ):
            """Does it.

            At length."""
            return days, part, names, side, limit

        listed = Tool(tool).listed()
        self.assertEqual(listed["description"], "Does it.\n\nAt length.")
        schema = listed["inputSchema"]
        self.assertEqual(schema["required"], ["days"])
        p = schema["properties"]
        self.assertEqual(p["days"], {"type": "integer", "description": "how many"})
        self.assertEqual(p["part"], {"type": "number", "default": 0.5})
        self.assertEqual((p["names"]["type"], p["names"]["items"]), ("array", {"type": "string"}))
        self.assertEqual(p["side"], {"enum": ["buy", "sell"], "default": "buy"})
        self.assertEqual(p["limit"]["anyOf"], [{"type": "integer"}, {"type": "null"}])
        self.assertEqual(p["anything"], {"default": None})

        call = Tool(tool).call
        result = call({"days": 3.0, "part": 2, "names": ["a"], "limit": 4})
        self.assertEqual(repr(result), "(3, 2.0, ['a'], 'buy', 4)")
        for wrong in ({}, {"days": "3"}, {"days": 1, "names": [1]}, {"days": 1, "side": "hold"},
                      {"days": 1, "limit": "x"}, {"days": 1, "more": 1}, {"days": float("inf")}):
            with self.assertRaises(WrongArgument, msg=wrong):
                call(wrong)

    def test_functions_that_cannot_be_tools(self):
        def many(*args):
            pass

        def strange(when: complex):
            pass

        for function in (many, strange):
            with self.assertRaises(TypeError):
                Tool(function)
        with self.assertRaises(ValueError):
            Tool(lambda: None)


if __name__ == "__main__":
    unittest.main()
