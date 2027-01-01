"""Every module in this folder adds its conversions: a dict CONVERSIONS that maps a pair of
units, (from, to), to the function that converts a value."""

import importlib
import pkgutil

CONVERSIONS = {}
for _module in pkgutil.iter_modules(__path__):
    CONVERSIONS.update(importlib.import_module(f"{__name__}.{_module.name}").CONVERSIONS)
