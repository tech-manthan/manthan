from pkg.parse import parse_pine, parse_cedar, parse_raven
from pkg.render import render_ember, render_tundra, render_pine
from pkg.store import store_raven, store_iris
from pkg.net import net_quartz, net_nectar, net_grove


def main(x):
    x = parse_pine(x)
    x = parse_cedar(x)
    x = parse_raven(x)
    x = render_ember(x)
    x = render_tundra(x)
    x = render_pine(x)
    x = store_raven(x)
    x = store_iris(x)
    x = net_quartz(x)
    x = net_nectar(x)
    x = net_grove(x)
    return x
