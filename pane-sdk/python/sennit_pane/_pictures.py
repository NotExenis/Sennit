"""Pictures as the bytes of a PNG or JPEG file."""
import io
import struct
import zlib


def encode(source):
    """PNG or JPEG bytes, a matplotlib figure or a Pillow image, as bytes."""
    if isinstance(source, (bytes, bytearray, memoryview)):
        data = bytes(source)
        kind(data)
        return data
    out = io.BytesIO()
    if hasattr(source, "savefig"):
        source.savefig(out, format="png", dpi="figure")
    elif hasattr(source, "save") and hasattr(source, "mode"):
        source.save(out, "PNG", compress_level=1)
    else:
        raise TypeError(
            "a picture is PNG or JPEG bytes, a matplotlib figure or a Pillow image, "
            f"not {type(source).__name__}"
        )
    return out.getvalue()


def is_picture(value):
    return (
        isinstance(value, (bytes, bytearray, memoryview))
        or hasattr(value, "savefig")
        or (hasattr(value, "save") and hasattr(value, "mode"))
    )


def kind(data):
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return "png"
    if data.startswith(b"\xff\xd8\xff"):
        return "jpeg"
    raise ValueError("a picture has to be PNG or JPEG")


def check_frame(frame, count):
    """`frame`: the message. `count`: the bytes that go with it."""
    for name in ("seq", "width", "height"):
        if type(frame.get(name)) is not int or frame[name] < (name != "seq"):
            raise ValueError(f"a frame needs a whole number as {name}, not {frame.get(name)!r}")
    if frame.get("format") in ("bgra", "rgba"):
        needed = frame["width"] * frame["height"] * 4
        if count != needed:
            size = f"{frame['width']} x {frame['height']}"
            raise ValueError(f"a raw frame of {size} has {needed} bytes, not {count}")
    elif frame.get("format") not in ("png", "jpeg"):
        raise ValueError(f"the format of a frame is bgra, rgba, png or jpeg, not {frame.get('format')!r}")


def of_frame(frame, data):
    """A frame as PNG or JPEG bytes."""
    if frame["format"] not in ("bgra", "rgba"):
        return data
    rgb = bytearray(len(data) // 4 * 3)
    for to, name in enumerate("rgb"):
        rgb[to::3] = data[frame["format"].index(name) :: 4]
    return png(frame["width"], frame["height"], rgb)


def png(width, height, rgb):
    """A PNG file from raw pixels: 3 bytes (red, green, blue) each, row by row from the top."""
    if len(rgb) != width * height * 3:
        raise ValueError(f"{width} x {height} pixels need {width * height * 3} bytes, not {len(rgb)}")

    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))

    row = width * 3
    pixels = b"".join(b"\0" + bytes(rgb[y * row : (y + 1) * row]) for y in range(height))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(pixels, 1))
        + chunk(b"IEND", b"")
    )
