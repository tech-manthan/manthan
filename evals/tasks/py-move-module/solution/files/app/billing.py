from app.timeutil import iso, next_weekday


def due_date(issued):
    return iso(next_weekday(issued))
