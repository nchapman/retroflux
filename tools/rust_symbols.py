# SPDX-License-Identifier: MIT
"""Rename the crates inside Rust v0 symbol names.

A symbol names each crate with an ID that changes with the target, features
and package source. Back references count characters from the start of the
symbol, so changing the length of an ID means rewriting those too.
Grammar: https://doc.rust-lang.org/rustc/symbol-mangling/v0.html
"""

import re


DIGITS = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
SYMBOL = re.compile(r"_R[0-9A-Za-z_]+")
IDENTIFIER = re.compile(r"(u?)(0|[1-9][0-9]*)(_?)")
NUMBER = re.compile(r"[0-9A-Za-z]*_")
HEX = re.compile(r"n?[0-9a-f]*_")


def encode(number):
    """Base 62 where a lone underscore is zero."""
    if number == 0:
        return "_"
    number -= 1
    text = ""
    while True:
        number, digit = divmod(number, 62)
        text = DIGITS[digit] + text
        if not number:
            return text + "_"


def decode(text):
    value = 0
    for digit in text[:-1]:
        value = value * 62 + DIGITS.index(digit)
    return value + 1 if len(text) > 1 else 0


class _Rewriter:
    def __init__(self, symbol, crate_id):
        self.text = symbol.removeprefix("_R")
        self.crate_id = crate_id
        self.at = 0
        self.out = []
        self.length = 0
        self.moved = {}  # where each node starts: old offset to new offset

    def peek(self):
        return self.text[self.at:self.at + 1]

    def emit(self, text):
        self.out.append(text)
        self.length += len(text)

    def take(self, expected=None):
        char = self.peek()
        if not char or (expected and char not in expected):
            raise ValueError(f"unsupported symbol _R{self.text} at {self.at}")
        self.at += 1
        self.emit(char)
        return char

    def match(self, pattern):
        found = pattern.match(self.text, self.at)
        if not found:
            raise ValueError(f"unsupported symbol _R{self.text} at {self.at}")
        self.at = found.end()
        return found

    def number(self):
        self.emit(self.match(NUMBER)[0])

    def disambiguator(self):
        if self.peek() == "s":
            self.take()
            self.number()

    def name(self):
        found = self.match(IDENTIFIER)
        end = self.at + int(found[2])
        if end > len(self.text):
            raise ValueError(f"truncated symbol _R{self.text}")
        name = self.text[self.at:end]
        self.at = end
        self.emit(found[0] + name)

    def crate(self):
        old = 0
        if self.peek() == "s":
            self.at += 1
            old = decode(self.match(NUMBER)[0]) + 1
        found = IDENTIFIER.match(self.text, self.at)
        if not found:
            raise ValueError(f"unsupported symbol _R{self.text} at {self.at}")
        name = self.text[found.end():found.end() + int(found[2])]
        new = self.crate_id(name, old)
        if new:
            self.emit("s" + encode(new - 1))
        self.name()

    def back_reference(self):
        self.at += 1
        target = decode(self.match(NUMBER)[0])
        if target not in self.moved:
            raise ValueError(f"unsupported back reference in _R{self.text}")
        self.emit("B" + encode(self.moved[target]))

    def until_end(self, node):
        while self.peek() != "E":
            node()
        self.take()

    def path(self):
        self.moved[self.at] = self.length
        if self.peek() == "B":
            return self.back_reference()
        kind = self.take("CMXYNI")
        if kind == "C":
            self.crate()
        elif kind in "MX":
            self.disambiguator()
            self.path()
            self.type()
            if kind == "X":
                self.path()
        elif kind == "Y":
            self.type()
            self.path()
        elif kind == "N":
            self.take()
            self.path()
            self.disambiguator()
            self.name()
        else:
            self.path()
            self.until_end(self.argument)

    def argument(self):
        if self.peek() == "L":
            self.take()
            self.number()
        elif self.peek() == "K":
            self.take()
            self.constant()
        else:
            self.type()

    def type(self):
        kind = self.peek()
        if kind and kind in "CMXYNIB":
            return self.path()
        self.moved[self.at] = self.length
        self.take()
        if kind.islower():
            return
        if kind == "A":
            self.type()
            self.constant()
        elif kind in "SPO":
            self.type()
        elif kind in "RQ":
            if self.peek() == "L":
                self.argument()
            self.type()
        elif kind == "T":
            self.until_end(self.type)
        elif kind == "F":
            self.function()
        elif kind == "D":
            self.binder()
            self.until_end(self.bound)
            self.take("L")
            self.number()
        else:
            raise ValueError(f"unsupported symbol _R{self.text} at {self.at}")

    def binder(self):
        if self.peek() == "G":
            self.take()
            self.number()

    def function(self):
        self.binder()
        if self.peek() == "U":
            self.take()
        if self.peek() == "K":
            self.take()
            if self.peek() == "C":
                self.take()
            else:
                self.name()
        self.until_end(self.type)
        self.type()

    def bound(self):
        self.path()
        while self.peek() == "p":
            self.take()
            self.name()
            self.argument()

    def constant(self):
        if self.peek() == "B":
            return self.back_reference()
        self.moved[self.at] = self.length
        if self.take() == "p":
            return
        self.emit(self.match(HEX)[0])

    def run(self):
        self.path()
        if self.at < len(self.text):  # the crate that instantiated a generic
            self.path()
        if self.at != len(self.text):
            raise ValueError(f"unsupported symbol _R{self.text} at {self.at}")
        return "_R" + "".join(self.out)


def rename(symbol, crate_id):
    """Replace every crate ID in `symbol` with `crate_id(name, old)`.

    Zero means no ID. Raise ValueError for a symbol this can't follow exactly.
    """
    try:
        return _Rewriter(symbol, crate_id).run()
    except RecursionError:
        raise ValueError("symbol is nested too deeply") from None


def crates(symbol):
    """The (name, ID) pairs in a symbol."""
    found = set()

    def visit(name, old):
        found.add((name, old))
        return old

    rename(symbol, visit)
    return found
