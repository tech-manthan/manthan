"""Response objects: plain dicts and lists, with attribute access as a convenience.

``reply.choices[0].message.content`` and ``reply["choices"][0]["message"]["content"]`` are the
same value, so code written for the OpenAI library reads the same. The TypedDicts in
``manthan.types`` describe the shapes.
"""

from __future__ import annotations

from typing import Any

__all__ = ["ManthanObject", "ManthanList", "wrap"]


class ManthanObject(dict):
    """A dict whose keys can also be read as attributes."""

    __slots__ = ()

    def __getattr__(self, name: str) -> Any:
        try:
            return self[name]
        except KeyError:
            raise AttributeError(name) from None

    def __getitem__(self, key: Any) -> Any:
        return wrap(dict.__getitem__(self, key))

    def get(self, key: Any, default: Any = None) -> Any:
        return wrap(dict.get(self, key, default))

    def to_dict(self) -> dict:
        """A plain copy (nested values stay as the server sent them)."""
        return dict(self)


class ManthanList(list):
    """A list whose items are wrapped like :class:`ManthanObject`."""

    __slots__ = ()

    def __getitem__(self, index: Any) -> Any:
        return wrap(list.__getitem__(self, index))

    def __iter__(self):
        return (wrap(v) for v in list.__iter__(self))


def wrap(value: Any) -> Any:
    """Wraps dicts and lists (lazily: nested values are wrapped when read)."""
    if isinstance(value, (ManthanObject, ManthanList)):
        return value
    if isinstance(value, dict):
        return ManthanObject(value)
    if isinstance(value, list):
        return ManthanList(value)
    return value
