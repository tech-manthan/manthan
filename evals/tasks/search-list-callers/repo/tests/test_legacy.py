from lib import legacy


def test_old():
    assert legacy.old_fetch('x') == 'GET x'
