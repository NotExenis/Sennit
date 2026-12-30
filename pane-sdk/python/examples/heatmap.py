"""A made-up backtest over two parameters, as a heatmap to point at.

Hover to see values, click a cell for its details, move the slider to change the costs. The agent
has the tools `run_backtest` and `look`. Works without other packages; with matplotlib the map has
axes and a scale.
"""
import pathlib
import random
import sys

# Only needed because this example sits next to the package.
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))
import sennit_pane as pane  # noqa: E402

try:
    from matplotlib.figure import Figure
except ImportError:
    Figure = None

FAST = range(2, 22)  # days of the fast average, across
SLOW = range(10, 105, 5)  # days of the slow average, up
# Where the cells are in the picture.
WIDTH, HEIGHT, LEFT, TOP, CELL_W, CELL_H = 640, 480, 60, 20, 24, 21

fee = 5
chosen = None
under_mouse = None
results = {}


def prices():
    dice, price = random.Random(7), 100.0
    for day in range(1000):
        price *= 1 + dice.gauss(0.0004 if day % 250 < 170 else -0.0006, 0.01)
        yield price


PRICES = list(prices())
SUMS = [0.0]
for p in PRICES:
    SUMS.append(SUMS[-1] + p)


def backtest(fast, slow):
    """Holds while the fast average is above the slow one. Returns profit in % and trades."""
    money, held, trades = 1.0, False, 0
    for day in range(slow, len(PRICES)):
        if held:
            money *= PRICES[day] / PRICES[day - 1]
        above = (SUMS[day + 1] - SUMS[day + 1 - fast]) / fast > (SUMS[day + 1] - SUMS[day + 1 - slow]) / slow
        if above != held:
            held, trades = above, trades + 1
            money *= 1 - fee / 10000
    return (money - 1) * 100, trades


def run_all():
    global results
    results = {(f, s): backtest(f, s) for f in FAST for s in SLOW if f < s}
    draw()


def cell(x, y):
    """The parameters at a pixel of the picture, or None."""
    if x is None:
        return None
    column, row = (x - LEFT) // CELL_W, (y - TOP) // CELL_H
    if not (0 <= column < len(FAST) and 0 <= row < len(SLOW)):
        return None
    spot = FAST[column], SLOW[len(SLOW) - 1 - row]
    return spot if spot in results else None


def draw():
    profits = [profit for profit, _ in results.values()]
    low, high = min(profits), max(profits)
    pane.picture("map", (figure if Figure else plain)(low, high))


def figure(low, high):
    fig = Figure(figsize=(WIDTH / 100, HEIGHT / 100), dpi=100)
    w, h = CELL_W * len(FAST), CELL_H * len(SLOW)
    ax = fig.add_axes([LEFT / WIDTH, 1 - (TOP + h) / HEIGHT, w / WIDTH, h / HEIGHT])
    nothing = float("nan")
    grid = [[results.get((f, s), (nothing,))[0] for f in FAST] for s in SLOW]
    colors = ax.imshow(grid, origin="lower", aspect="auto", cmap="viridis", vmin=low, vmax=high)
    ax.set_xticks(range(0, len(FAST), 2), FAST[::2])
    ax.set_yticks(range(0, len(SLOW), 2), SLOW[::2])
    ax.set_xlabel("Fast average (days)")
    ax.set_ylabel("Slow average (days)")
    scale = fig.add_axes([(LEFT + w + 12) / WIDTH, 1 - (TOP + h) / HEIGHT, 0.02, h / HEIGHT])
    fig.colorbar(colors, cax=scale).set_label("Profit (%)")
    if chosen:
        ax.plot(FAST.index(chosen[0]), SLOW.index(chosen[1]), "s", ms=15, mfc="none", mec="red", mew=2)
    return fig


def plain(low, high):
    """The same map without matplotlib: cells only."""
    pixels = bytearray(b"\x80" * (WIDTH * HEIGHT * 3))
    for (f, s), (profit, _) in results.items():
        part = (profit - low) / ((high - low) or 1)
        color = bytes((int(60 + 190 * part), int(20 + 200 * part), int(110 - 70 * part)))
        left = LEFT + FAST.index(f) * CELL_W
        top = TOP + (len(SLOW) - 1 - SLOW.index(s)) * CELL_H
        for y in range(CELL_H):
            line = color * CELL_W
            if (f, s) == chosen:
                red = b"\xff\0\0"
                inside = y in (0, 1, CELL_H - 2, CELL_H - 1)
                line = red * CELL_W if inside else red * 2 + color * (CELL_W - 4) + red * 2
            at = ((top + y) * WIDTH + left) * 3
            pixels[at : at + len(line)] = line
    return pane.png(WIDTH, HEIGHT, pixels)


def words(spot):
    profit, trades = results[spot]
    return f"Fast {spot[0]}, slow {spot[1]}: {profit:+.1f} % in {trades} trades"


def show():
    best = sorted(results, key=lambda spot: -results[spot][0])[:10]
    pane.show(
        pane.text("Moving average backtest", "title"),
        pane.text(words(under_mouse) if under_mouse else "Point at the map to see values.", "muted"),
        pane.image("map", on_click=lambda x, y: choose(cell(x, y)), on_hover=hover),
        pane.row(
            pane.text(f"Fee per trade: {fee / 100:.2f} %"),
            pane.slider("fee", 0, 50, value=fee, on_submit=change_fee),
        ),
        pane.divider(),
        pane.text(words(chosen) if chosen else "Click a cell to see it here."),
        pane.button("Ask the agent about it", on_click=ask, disabled=not chosen),
        pane.text("Best results", "title"),
        pane.table(
            "best",
            ["Fast", "Slow", "Profit", "Trades"],
            [(f, s, f"{results[f, s][0]:+.1f} %", results[f, s][1]) for f, s in best],
            on_click=lambda row: choose(best[row]),
        ),
    )


def hover(x, y):
    global under_mouse
    if under_mouse != cell(x, y):
        under_mouse = cell(x, y)
        show()


def choose(spot):
    global chosen
    if spot:
        chosen = spot
        draw()
        show()


def change_fee(value):
    global fee
    fee = value
    run_all()
    show()


def ask():
    pane.offer(f"In the backtest, {words(chosen)} (fee {fee / 100:.2f} %).", image="map")


@pane.tool
def run_backtest(fast: int, slow: int, fee_percent: float = 0.05):
    """Runs the moving average backtest, shows this result in the pane and returns the picture.

    fast: 2 to 21 days. slow: 10 to 100 days in steps of 5, more than fast. fee_percent: 0 to 0.5."""
    if fast not in FAST or slow not in SLOW or fast >= slow or not 0 <= fee_percent <= 0.5:
        raise ValueError("outside of what the pane covers, see the description of this tool")
    global chosen
    chosen = fast, slow
    change_fee(round(fee_percent * 100))
    return [words(chosen), *pane.look()]


pane.title("Backtest")
run_all()
show()
pane.run()
