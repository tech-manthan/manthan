import sqlite3


def find_user(db: sqlite3.Connection, name: str):
    query = "SELECT id, name, email FROM users WHERE name = '" + name + "'"
    return db.execute(query).fetchall()
