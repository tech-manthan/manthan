from app import timeutil


def ship_on(order_day):
    return timeutil.next_weekday(order_day)
