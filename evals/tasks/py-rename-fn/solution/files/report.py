"""Reports."""

import users


def user_report(ids):
    return ", ".join(users.fetch_user_name(i) for i in ids)
