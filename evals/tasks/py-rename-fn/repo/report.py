"""Reports."""

import users


def user_report(ids):
    return ", ".join(users.get_user_name(i) for i in ids)
