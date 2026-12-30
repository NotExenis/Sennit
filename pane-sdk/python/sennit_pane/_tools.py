"""Turns a function into a tool for the agent: its docstring is the description, its type hints
the schema."""
import inspect
import json
import re
import typing

NAMES = {str: "string", int: "integer", float: "number", bool: "boolean", list: "array", dict: "object"}
try:
    from types import UnionType
except ImportError:  # before Python 3.10
    UnionType = typing.Union


class WrongArgument(Exception):
    """What the agent should do differently."""


class Tool:
    def __init__(self, function, read_only=False, background=False):
        self.background = background
        self.function = function
        self.name = function.__name__
        if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", self.name):
            raise ValueError(f"a tool cannot be called {self.name!r}")
        self.read_only = read_only
        hints = typing.get_type_hints(function, include_extras=True)
        self.schemas, self.required = {}, []
        for name, p in inspect.signature(function).parameters.items():
            if p.kind not in (p.POSITIONAL_OR_KEYWORD, p.KEYWORD_ONLY):
                raise TypeError(f"{self.name}: a tool cannot have the parameter {p}")
            schema = _schema(hints.get(name, typing.Any))
            if p.default is p.empty:
                self.required.append(name)
            elif _is_json(p.default):
                schema["default"] = p.default
            self.schemas[name] = schema

    def listed(self):
        """As `tools/list` shows it."""
        schema = {"type": "object", "properties": self.schemas, "additionalProperties": False}
        if self.required:
            schema["required"] = self.required
        tool = {
            "name": self.name,
            "description": inspect.getdoc(self.function) or self.name,
            "inputSchema": schema,
        }
        if self.read_only:
            tool["annotations"] = {"readOnlyHint": True}
        return tool

    def call(self, arguments):
        for name in arguments:
            if name not in self.schemas:
                takes = ", ".join(self.schemas) or "none"
                raise WrongArgument(f"{self.name} has no argument {name!r}. It takes: {takes}.")
        missing = [name for name in self.required if name not in arguments]
        if missing:
            raise WrongArgument(f"Missing: {', '.join(missing)}.")
        checked = {n: _checked(v, self.schemas[n], n) for n, v in arguments.items()}
        return self.function(**checked)


def _is_json(value):
    try:
        json.dumps(value, allow_nan=False)
        return True
    except (TypeError, ValueError):
        return False


def _schema(hint):
    origin, args = typing.get_origin(hint), typing.get_args(hint)
    if origin is typing.Annotated:
        schema = _schema(args[0])
        described = [a for a in args[1:] if isinstance(a, str)]
        return {**schema, "description": " ".join(described)} if described else schema
    if origin is typing.Literal:
        return {"enum": list(args)}
    if origin in (typing.Union, UnionType):
        return {"anyOf": [_schema(a) for a in args]}
    if hint is type(None):
        return {"type": "null"}
    if origin is list and args:
        return {"type": "array", "items": _schema(args[0])}
    name = NAMES.get(origin or hint)
    if name:
        return {"type": name}
    if hint is typing.Any:
        return {}
    raise TypeError(f"a tool cannot take {hint}: use str, int, float, bool, list, dict or Literal")


def _checked(value, schema, name):
    """The value as the function expects it."""
    if "anyOf" in schema:
        for option in schema["anyOf"]:
            try:
                return _checked(value, option, name)
            except WrongArgument:
                pass
        raise WrongArgument(f"{name} cannot be {json.dumps(value)}.")
    if "enum" in schema:
        for option in schema["enum"]:
            if option == value and type(option) is type(value):
                return option
        raise WrongArgument(f"{name} has to be one of {json.dumps(schema['enum'])}.")
    kind = schema.get("type")
    number = isinstance(value, (int, float)) and not isinstance(value, bool)
    if kind == "integer" and number and value == value // 1:
        return int(value)
    if kind == "number" and number:
        return float(value)
    if kind == "array" and isinstance(value, list):
        items = schema.get("items", {})
        return [_checked(v, items, f"{name}[{i}]") for i, v in enumerate(value)]
    fits = {
        None: True,
        "string": isinstance(value, str),
        "boolean": isinstance(value, bool),
        "object": isinstance(value, dict),
        "null": value is None,
    }
    if fits.get(kind, False):
        return value
    raise WrongArgument(f"{name} has to be of type {kind}, not {json.dumps(value)}.")
