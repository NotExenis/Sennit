"""Matplotlib figures in the look of Sennit."""


def _mix(a, b, part):
    a, b = ([int(c[i : i + 2], 16) for i in (1, 3, 5)] for c in (a, b))
    return "#" + "".join(f"{round(x + (y - x) * part):02x}" for x, y in zip(a, b))


def figure(theme, width, height, scale):
    """`width` and `height` as they appear in the pane, `scale` as in the message `size`."""
    import matplotlib
    from matplotlib import font_manager
    from matplotlib.colors import LinearSegmentedColormap
    from matplotlib.figure import Figure

    dark, given = theme.get("dark", True), theme.get("colors") or {}
    back = given.get("background") or ("#14161c" if dark else "#ffffff")
    ink = given.get("foreground") or ("#eceff4" if dark else "#191b20")
    main = given.get("primary") or "#4c8df5"
    bad = given.get("danger") or "#e0504f"
    soft, line = _mix(back, ink, 0.65), _mix(back, ink, 0.12)
    # The first is the color of the app. All can be told apart on dark and on light.
    others = ["#f0924b", "#2fb5a0", "#d56fae", "#d9b13b", "#6aa9e9"]
    if not dark:
        others = ["#d9641e", "#0f8a78", "#b8408a", "#9a7400", "#2a78c0"]
    ramps = {
        "pane": [_mix(back, main, 0.10), _mix(back, main, 0.55), main, _mix(main, ink, 0.65)],
        "pane_diverging": [bad, _mix(back, bad, 0.45), _mix(back, ink, 0.10), _mix(back, main, 0.5), main],
    }
    for name, stops in ramps.items():
        ramp = LinearSegmentedColormap.from_list(name, stops)
        if name in matplotlib.colormaps:
            matplotlib.colormaps.unregister(name)
        matplotlib.colormaps.register(ramp)
    installed = {f.name for f in font_manager.fontManager.ttflist}
    wanted = [theme.get("font"), "Segoe UI", "Helvetica Neue", "Noto Sans"]
    # For everything made from now on, as axes and lines are added to the figure later.
    matplotlib.rcParams.update(
        {
            # For `pyplot.subplots()` without a size.
            "figure.figsize": (width / 96, height / 96),
            "figure.dpi": 96 * scale,
            "figure.constrained_layout.use": True,
            "figure.facecolor": back,
            "figure.edgecolor": back,
            "savefig.facecolor": back,
            "axes.facecolor": back,
            "axes.edgecolor": line,
            "axes.labelcolor": soft,
            "axes.titlecolor": ink,
            "axes.titlelocation": "left",
            "axes.titlesize": 10,
            "axes.titleweight": "bold",
            "axes.titlepad": 10,
            "axes.labelsize": 9,
            "axes.spines.top": False,
            "axes.spines.right": False,
            "axes.grid": True,
            "axes.axisbelow": True,
            "axes.prop_cycle": matplotlib.cycler(color=[main, *others]),
            "axes3d.xaxis.panecolor": back,
            "axes3d.yaxis.panecolor": back,
            "axes3d.zaxis.panecolor": back,
            "grid.color": line,
            "grid.linewidth": 0.6,
            "xtick.color": line,
            "ytick.color": line,
            "xtick.labelcolor": soft,
            "ytick.labelcolor": soft,
            "xtick.labelsize": 8.5,
            "ytick.labelsize": 8.5,
            "text.color": ink,
            "font.family": [f for f in wanted if f in installed] + ["DejaVu Sans"],
            "font.size": 9,
            "legend.frameon": False,
            "legend.fontsize": 9,
            "lines.linewidth": 1.6,
            "patch.edgecolor": back,
            "image.cmap": "pane",
        }
    )
    # 96 points to the inch, so that text has the size of the text around it.
    return Figure(figsize=(width / 96, height / 96), dpi=96 * scale, layout="constrained")
