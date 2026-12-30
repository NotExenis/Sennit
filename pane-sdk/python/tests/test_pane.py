"""Real programs against the stand-in for Sennit."""
import pathlib
import sys
import tempfile
import threading
import time
import unittest

from sennit_pane import png
from sennit_pane._pane import LOOK
from sennit_pane.testing import Sennit
from tests.program import ProgramTest


class Program(ProgramTest):
    def test_every_widget_and_what_it_calls(self):
        app = self.start("""
            said = []
            def say(*words):
                said.append(repr(words))
                show()
            def show():
                pane.show(
                    pane.text("Title", "title"),
                    pane.button("ü" * 500), pane.button(""), pane.row(pane.button("Go", on_click=lambda: say("go")), pane.button("Go")),
                    pane.checkbox("Fees", on=True, on_change=lambda on: say("fees", on)),
                    pane.input("name", placeholder="Name", on_change=lambda t: say("typing", t),
                               on_submit=lambda t: say("name", t)),
                    pane.slider("days", 1, 10, on_change=lambda n: say("sliding", n),
                                on_submit=lambda n: say("days", n)),
                    pane.slider("part", 0, 1, step=0.5, on_submit=lambda n: say("part", n)),
                    pane.select("market", ["ES", "NQ"], on_change=lambda t: say("market", t)),
                    pane.table("trades", ["Day", "Profit"], [(1, 2.5), (2, -1)],
                               on_click=lambda row: say("row", row)),
                    pane.scroll(pane.progress(0.5), pane.divider()),
                    pane.image("map", on_click=lambda x, y: say("point", x, y),
                               on_hover=lambda x, y: say("hover", x, y)),
                    None,
                    *said,
                )
            pane.picture("map", pane.png(1, 1, b"abc"))
            pane.title("All")
            show()
            pane.run()
            """)
        app.wait_for("# Title")
        self.assertEqual(app.title, "All")
        self.assertEqual(app.pictures["map"], png(1, 1, b"abc"))
        self.assertEqual(app.find("Go 2")["label"], "Go")
        for act, heard in [
            (lambda: app.click("Go"), "('go',)"),
            (lambda: app.toggle("Fees"), "('fees', False)"),
            (lambda: app.change("name", "A"), "('typing', 'A')"),
            (lambda: app.submit("name", "Añ"), "('name', 'Añ')"),
            (lambda: app.change("days", 3.0), "('sliding', 3)"),
            (lambda: app.submit("days", 4.0), "('days', 4)"),
            (lambda: app.submit("part", 0.5), "('part', 0.5)"),
            (lambda: app.submit("market", "NQ"), "('market', 'NQ')"),
            (lambda: app.click("trades", row=1), "('row', 1)"),
            (lambda: app.point("map", 4, 5), "('point', 4, 5)"),
            (lambda: app.hover("map", 0, 6), "('hover', 0, 6)"),
            (lambda: app.hover("map"), "('hover', None, None)"),
        ]:
            act()
            app.wait_for(heard)
        self.assertIn("name: 'Añ'", app.text())
        self.assertEqual(app.close(), 0)

    def test_what_the_user_set_stays_until_the_program_changes_it(self):
        app = self.start("""
            start, n = 3, 0
            def again():
                global n
                n += 1
                pane.show(pane.slider("s", 0, 10, value=start), pane.button("again", again),
                          pane.button("change", change), pane.button("set", reset),
                          pane.input("i"), pane.checkbox("c"),
                          f"{n}: {pane.value('s')!r} {pane.value('i')!r} {pane.value('no', 1)}")
            def change():
                global start
                start = 8
                again()
            def reset():
                pane.set("s", 1)
                pane.set("c", True)
            again()
            pane.run()
            """)
        app.wait_for("1: None None 1")
        app.submit("s", 5.0)
        app.change("i", "typed")
        app.click("again")
        app.wait_for("2: 5 'typed' 1")
        self.assertEqual(app.find("s")["value"], 5)
        app.click("change")
        app.wait_for("s: 8")
        app.click("set")
        app.wait_for("s: 1")
        app.wait_for("[x] c")

    def test_nothing_else_reaches_the_messages(self):
        app = self.start(r"""
            import os, subprocess, sys
            print("early ü")
            pane.show("Hello")
            print("late")
            os.write(1, b"straight\n")
            subprocess.run([sys.executable, "-c", "print('child', repr(input.__name__)); import sys; print(sys.stdin.read() == '')"])
            pane.show("Done")
            pane.run()
            """)
        app.wait_for("Done")
        for line in ["early ü", "late", "straight", "child 'input'", "True"]:
            app.wait_for(lambda: line in app.log)

    def test_an_error_in_a_function_does_not_end_the_program(self):
        app = self.start("""
            pane.show(pane.button("bad", lambda: 1 / 0), pane.button("good", lambda: pane.show("fine")))
            pane.run()
            """)
        app.click("bad")
        app.click("good")
        app.wait_for("fine")
        app.wait_for(lambda: any("ZeroDivisionError" in line for line in app.log))

    def test_what_sennit_would_stop_the_program_for_is_an_error_here(self):
        app = self.start("""
            wrong = []
            for bad in [
                lambda: pane.show("x" * 2_000_000),
                lambda: pane.show(pane.progress(float("nan"))),
                lambda: pane.show(pane.input("a"), pane.input("a")),
                lambda: pane.show(3),
                lambda: pane.show(pane.input("")),
                lambda: pane.show(pane.image("ü" * 101)),
                lambda: pane.slider("a", 1, 1),
                lambda: pane.slider("a", 1, 2, step=0),
                lambda: pane.text("a", "huge"),
                lambda: pane.picture("a", b"GIF89a"),
                lambda: pane.picture("a", 5),
                lambda: pane.offer("a", image="none"),
                lambda: pane.on("clik"),
            ]:
                try:
                    bad()
                except (ValueError, TypeError):
                    wrong.append("x")
            pane.show("wrong: " + "".join(wrong))
            pane.run()
            """)
        app.wait_for("wrong: " + "x" * 13)

    def test_sends_from_many_threads_do_not_mix(self):
        app = self.start("""
            import threading
            def work(n):
                for i in range(30):
                    pane.picture(f"p{n}", pane.png(100, 100, bytes([n, 10, 13]) * 10000))
                    pane.show(f"{n} {i}")
            threads = [threading.Thread(target=work, args=(n,)) for n in range(8)]
            for t in threads: t.start()
            for t in threads: t.join()
            pane.show("all sent")
            pane.run()
            """)
        app.wait_for("all sent")
        for n in range(8):
            self.assertEqual(app.pictures[f"p{n}"], png(100, 100, bytes([n, 10, 13]) * 10000))

    def test_only_the_newest_mouse_position_counts_when_busy(self):
        app = self.start("""
            import time
            seen = []
            def hover(x, y):
                time.sleep(0.5)
                seen.append(x)
                pane.show(pane.image("m", on_hover=hover), f"seen {seen}")
            pane.show(pane.image("m", on_hover=hover))
            pane.run()
            """)
        for x in range(50):
            app.hover("m", x, 0)
        app.wait_for("49]")
        self.assertLessEqual(app.text().count(","), 2)

    def test_offers_files_and_other_messages(self):
        app = self.start("""
            pane.picture("m", pane.png(1, 1, b"abc"))
            def give():
                pane.offer("Look", image="m")
                pane.open_file("a.py", 3)
                pane.copy("text")
            pane.on("text")(lambda m: pane.show(pane.button("Give", give)))
            @pane.on("saved")
            def saved(m):
                pane.show(f"{m['by']} saved {m['path']}")
            pane.on("theme")(lambda m: pane.show(f"dark: {pane.theme()['dark']}"))
            pane.show(f"{pane.folder()} {pane.data_dir().is_dir()}")
            pane.run()
            """)
        app.wait_for("None True")
        app.send(type="text", text="")
        app.click("Give")
        app.wait_for(lambda: app.copied)
        self.assertEqual(app.refused, [])
        self.assertEqual((app.offered["text"], app.offered["image"]), ("Look", "m"))
        self.assertEqual((app.opened, app.copied), ([("a.py", 3)], "text"))
        app.send(type="saved", path="b.py", by="agent")
        app.wait_for("agent saved b.py")
        app.send(type="theme", dark=False, colors={}, font="", font_size=14)
        app.wait_for("dark: False")
        app.send(type="error", text="too many widgets")
        app.wait_for(lambda: "Sennit: too many widgets" in app.log)

    def test_an_offer_needs_the_user(self):
        app = self.start("""
            @pane.tool
            def give():
                pane.offer("from a tool")
                pane.open_file("a.py")
                pane.copy("text")
            pane.show(
                pane.select("market", ["ES", "NQ"], on_change=lambda t: pane.offer(t)),
                pane.input("name", on_change=lambda t: pane.offer(t)),
            )
            pane.run()
            """)
        given = lambda: [m["type"] for m in app.refused]
        app.call("give")
        app.wait_for(lambda: given() == ["offer", "open_file", "copy"])
        self.assertEqual((app.offered, app.opened, app.copied), (None, [], None))
        app.wait_for(lambda: any("right after the user clicked" in line for line in app.log))
        # Typing is no choice, as in the app.
        app.change("name", "typed")
        app.wait_for(lambda: len(app.refused) == 4)
        app.submit("market", "NQ")
        app.wait_for(lambda: app.offered)
        self.assertEqual(app.offered["text"], "NQ")
        time.sleep(1.1)
        app.call("give")
        app.wait_for(lambda: len(app.refused) == 7)

    CANVAS = """
        log = []
        pane.on("drawn")(lambda m: log.append((m["seq"], m["shown"])))
        def frame(n):
            data = bytes([n, 1, 2, 255]) * 2
            pane.send({"type": "frame", "seq": n, "format": "bgra", "width": 2, "height": 1}, data)
        pane.on("text")(lambda m: pane.send({"type": "canvas", "label": f"{log}"}))
        pane.send({"type": "canvas", "label": "Two dots"})
        """

    def test_a_canvas_and_its_size(self):
        app = self.start(self.CANVAS + """
        frame(1)
        pane.on("size")(lambda m: pane.show(f"{m['width']} x {m['height']} at {m['scale']}"))
        pane.run()
        """)
        app.wait_for(lambda: app.frames)
        self.assertEqual(app.text(), "Two dots")
        app.send(type="text", text="")
        app.wait_for("[(1, True)]")
        app.size(300, 200, 1.5)
        app.wait_for("300 x 200 at 1.5")

    def test_a_frame_waits_for_the_answer_to_the_one_before(self):
        app = self.start(self.CANVAS + """
        for n in range(1, 6):
            frame(n)
        pane.run()
        """, answer_frames=None)
        sent = lambda: [m["seq"] for m, _ in app.frames]
        app.wait_for(lambda: app.frames)
        app.send(type="text", text="")
        app.wait_for("[(2, False), (3, False), (4, False)]")
        self.assertEqual(sent(), [1])
        app.drawn()
        app.wait_for(lambda: sent() == [1, 5])
        app.drawn(shown=False)
        app.send(type="text", text="")
        app.wait_for("(1, True), (5, False)]")

    def test_frames_can_be_refused(self):
        app = self.start(self.CANVAS + "frame(1); pane.run()", answer_frames=False)
        app.wait_for(lambda: app.frames)
        app.send(type="text", text="")
        app.wait_for("[(1, False)]")

    def test_look_shows_the_canvas(self):
        app = self.start("""
            @pane.tool
            def draw(format: str):
                data = {"bgra": bytes(range(8)), "rgba": bytes(range(8)), "png": pane.png(2, 1, b"abcdef")}
                message = {"type": "frame", "seq": 1, "width": 2, "height": 1, "format": format}
                pane.send(message, data[format])
            @pane.tool
            def widgets():
                pane.show("Words")
            pane.send({"type": "canvas", "label": "Two dots"})
            pane.run()
            """)
        app.wait_for("Two dots")
        self.assertEqual(app.call("look"), ("Two dots\nNothing is drawn yet.", [], False))
        for format, rgb in [("bgra", (2, 1, 0, 6, 5, 4)), ("rgba", (0, 1, 2, 4, 5, 6)), ("png", b"abcdef")]:
            app.call("draw", format=format)
            self.assertEqual(app.call("look"), ("Two dots", [png(2, 1, bytes(rgb))], False))
        app.call("widgets")
        self.assertEqual(app.call("look"), ("Words", [], False))

    def test_look_tells_what_went_wrong(self):
        app = self.start("""
            import threading
            def click():
                raise ValueError("in a click")
            def thread():
                raise ValueError("in a thread")
            pane.show(pane.button("Go", on_click=click))
            pane.later(lambda: threading.Thread(target=thread).start())
            pane.run()
            """)
        app.click("Go")
        app.wait_for(lambda: sum("ValueError: in a" in line for line in app.log) == 2)
        text = app.call("look").text
        self.assertIn("in a click", text)
        self.assertIn("in a thread", text)
        self.assertEqual(app.call("look").text, "[Go]")

    def test_frames_that_do_not_fit_are_an_error(self):
        app = self.start("""
            wrong = []
            good = {"type": "frame", "seq": 1, "format": "rgba", "width": 1, "height": 1}
            for change in ({"width": 2}, {"seq": None}, {"height": 0}, {"format": "gif"}):
                try:
                    pane.send({**good, **change}, b"abcd")
                except ValueError:
                    wrong.append("x")
            pane.show("wrong: " + "".join(wrong))
            pane.run()
            """)
        app.wait_for("wrong: xxxx")

    def test_waiting_moves_and_scrolling_are_merged_but_not_past_a_click(self):
        app = self.start("""
            import time
            seen = []
            @pane.on("pointer")
            def pointer(m):
                seen.append(f"{m['kind']} {m['x']}")
            @pane.on("wheel")
            def wheel(m):
                seen.append(f"wheel {m['dy']}{' ctrl' if m['mods']['ctrl'] else ''}")
            pane.on("focus")(lambda m: (pane.show("busy"), time.sleep(1)))
            pane.on("text")(lambda m: pane.show(", ".join(seen)))
            pane.show("ready")
            pane.run()
            """)
        app.wait_for("ready")
        app.send(type="focus", on=True)
        app.wait_for("busy")
        pointer = lambda kind, x: app.send(type="pointer", kind=kind, x=x, y=0, button=None, clicks=0, mods={})
        wheel = lambda dy, ctrl=False: app.send(type="wheel", x=0, y=0, dx=0, dy=dy, mods={"ctrl": ctrl})
        for x in range(4):
            pointer("move", x)
            wheel(2)
        pointer("down", 3)
        for x in range(4, 7):
            pointer("move", x)
        pointer("up", 6)
        pointer("move", 7)
        wheel(1)
        wheel(1, True)
        wheel(-3)
        app.send(type="text", text="")
        app.wait_for("move 3, wheel 8, down 3, move 6, up 6, move 7, wheel 1 ctrl, wheel -2")

    def test_later_runs_on_the_thread_of_run(self):
        app = self.start("""
            import threading, time
            main, order = threading.current_thread(), []
            def add(name):
                assert threading.current_thread() is main
                order.append(name)
                pane.show(" ".join(order))
                return name
            def work():
                got = pane.later(lambda: add("now")).result()
                pane.later(lambda: add("got " + got))
                try:
                    pane.later(lambda: 1 / 0).result()
                except ZeroDivisionError:
                    pane.later(lambda: add("failed"))
            pane.later(lambda: add("last"), 1.2)
            pane.later(lambda: add("never"), 0.6).cancel()
            pane.later(lambda: add("soon"), 0.5)
            threading.Thread(target=work).start()
            pane.run()
            """)
        app.wait_for("now got now failed soon last")

    def test_a_tool_in_the_background_leaves_the_pane_usable(self):
        app = self.start("""
            import threading
            go = threading.Event()
            @pane.tool(background=True)
            def slow(n: int) -> str:
                "Takes long."
                pane.later(lambda: pane.show("working", pane.button("Go", go.set))).result()
                go.wait(8)
                return pane.later(lambda: f"{n} {go.is_set()}").result()
            pane.show("ready")
            pane.run()
            """)
        app.wait_for("ready")
        answers = []
        asking = threading.Thread(target=lambda: answers.append(app.call("slow", n=3)))
        asking.start()
        app.click("Go")
        asking.join(10)
        self.assertEqual(answers, [("3 True", [], False)])

    def test_ends_when_told_or_when_sennit_is_gone(self):
        app = self.start("pane.show('up'); pane.run(); print('tidied up')")
        app.wait_for("up")
        self.assertEqual(app.close(), 0)
        self.assertIn("tidied up", app.log)

        for code in ["pane.show('up'); pane.run()", "import time; pane.show('up'); time.sleep(60)"]:
            app = self.start(code)
            app.wait_for("up")
            app.process.stdin.close()
            self.assertEqual(app.process.wait(5), 0)

    def test_a_program_may_end_by_itself(self):
        app = self.start("pane.show('up')")
        app.wait_for(lambda: app._ended)
        self.assertEqual(app.process.wait(5), 0)
        self.assertEqual(app.log, [])

    def test_the_lock_keeps_other_programs_out(self):
        code = """
            import time
            try:
                with pane.lock(timeout={0}):
                    pane.show("have it")
                    time.sleep(60)
            except TimeoutError:
                pane.show("taken")
            pane.run()
            """
        with tempfile.TemporaryDirectory() as folder:
            first = self.start(code.format(0), data_dir=folder)
            first.wait_for("have it")
            second = self.start(code.format(0.2), data_dir=folder)
            second.wait_for("taken")
            third = self.start(code.format(10), data_dir=folder)
            first.process.kill()
            third.wait_for("have it")
            for app in (second, third):
                app.process.kill()
                app.process.wait()

    def test_the_stand_in_notices_mistakes(self):
        for message, why in [
            ("{'type': 'view', 'root': {'type': 'knob'}}", "unknown type 'knob'"),
            ("{'type': 'view', 'root': {'type': 'button', 'id': 'a'}}", "without label"),
            ("{'type': 'view', 'root': {'type': 'progress', 'value': '1'}}", "cannot be '1'"),
            ("{'type': 'image', 'id': 'a', 'format': 'png'}", "PNG or JPEG"),
            ("{'type': 'ready', 'protocol': 1}", "once"),
            (
                "{'type': 'frame', 'seq': 1, 'format': 'rgba', 'width': 1, 'height': 1}, b'abcd'",
                "without a canvas",
            ),
        ]:
            app = self.start(f"pane.send({message}); pane.run()")
            with self.assertRaisesRegex(AssertionError, why):
                app.wait_for("never")

    def test_matplotlib_and_pillow(self):
        try:
            import matplotlib  # noqa: F401
            import PIL  # noqa: F401
        except ImportError:
            self.skipTest("matplotlib and Pillow are not installed")
        app = self.start("""
            from matplotlib.figure import Figure
            from PIL import Image
            pane.picture("f", Figure(figsize=(2, 1), dpi=50))
            pane.picture("i", Image.new("RGB", (7, 3)))
            pane.show("sent")
            pane.run()
            """)
        app.wait_for("sent")
        size = lambda data: (int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big"))
        self.assertEqual(size(app.pictures["f"]), (100, 50))
        self.assertEqual(size(app.pictures["i"]), (7, 3))


class Figures(ProgramTest):
    def test_a_figure_looks_like_sennit(self):
        try:
            import matplotlib  # noqa: F401
        except ImportError:
            self.skipTest("matplotlib is not installed")
        app = self.start("""
            def draw():
                fig = pane.figure(200)
                ax = fig.subplots()
                ax.plot([1, 2])
                print("back", ax.get_facecolor() == fig.get_facecolor())
                pane.picture("f", fig)
                pane.show(pane.button("draw", on_click=draw), "drawn")
            pane.show(pane.button("draw", on_click=draw))
            pane.run()
            """)
        app.wait_for("draw")
        app.size(1048, 900, 2.0)
        app.click("draw")
        app.wait_for("drawn")
        data = app.pictures["f"]
        self.assertEqual((int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big")), (1000, 400))
        self.assertIn("back True", "\n".join(app.log))


class Changed(ProgramTest):
    CODE = """
        @pane.tool
        def number():
            return "1"

        # Last: the tests call the tool as soon as they see this.
        pane.show(pane.text("here"))
        pane.run()
    """

    def test_changed_code_is_noticed_once_it_can_be_read(self):
        app = self.start(self.CODE)
        app.wait_for("here")
        self.assertEqual(app.call("number").text, "1")
        old = app.file.read_text("utf-8")
        app.file.write_text(old + "\ndef half(", encoding="utf-8")
        time.sleep(3 * LOOK)
        self.assertFalse(app.outdated)
        app.file.write_text(old.replace('"1"', '"2"'), encoding="utf-8")
        app.wait_for(lambda: app.outdated)
        # The agent is told, whatever it was told before.
        self.assertIn("changed after it started", app.call("number").text)

    def test_unchanged_code_and_other_files_are_not(self):
        app = self.start(self.CODE)
        app.wait_for("here")
        app.file.with_name("other.py").write_text("x = 1", encoding="utf-8")
        app.file.touch()
        time.sleep(4 * LOOK)
        self.assertFalse(app.outdated)
        self.assertEqual(app.call("number").text, "1")


class Example(unittest.TestCase):
    HEATMAP = pathlib.Path(__file__).parent.parent / "examples" / "heatmap.py"

    def try_heatmap(self, program):
        with Sennit(program, timeout=60) as app:
            app.wait_for("Point at the map")
            app.wait_for(lambda: "map" in app.pictures)
            before = app.pictures["map"]
            app.hover("map", 60 + 24 * 3 + 5, 20 + 21 * 18 + 5)
            app.wait_for("Fast 5, slow 10:")
            app.hover("map")
            app.wait_for("Point at the map")
            app.point("map", 60 + 24 * 3 + 5, 20 + 21 * 10 + 5)
            app.wait_for("Fast 5, slow 50:")
            self.assertNotEqual(app.pictures["map"], before)
            app.click("Ask the agent about it")
            app.wait_for(lambda: app.offered)
            self.assertIn("Fast 5, slow 50", app.offered["text"])
            app.submit("fee", 20.0)
            app.wait_for("0.20 %")
            app.click("best", row=0)
            app.wait_for(lambda: "Fast 5, slow 50:" not in app.text())
            self.assertEqual(set(app.tools()), {"look", "run_backtest"})
            answer = app.call("run_backtest", fast=8, slow=30, fee_percent=0.1)
            self.assertIn("Fast 8, slow 30", answer.text)
            self.assertEqual(answer.pictures, [app.pictures["map"]])
            self.assertEqual(app.find("fee")["value"], 10)
            self.assertTrue(app.call("run_backtest", fast=30, slow=10).is_error)
            looked = app.call("look")
            self.assertIn("Fast 8, slow 30", looked.text)
            self.assertEqual(looked.pictures, [app.pictures["map"]])
            self.assertEqual(app.close(), 0)

    def test_heatmap(self):
        self.try_heatmap(self.HEATMAP)

    def test_heatmap_without_matplotlib(self):
        code = f"import sys, runpy; sys.modules['matplotlib'] = None; runpy.run_path({str(self.HEATMAP)!r})"
        self.try_heatmap([sys.executable, "-c", code])


if __name__ == "__main__":
    unittest.main()
