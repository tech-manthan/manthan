from app.utils import dates


def ship_on(order_day):
    return dates.next_weekday(order_day)
