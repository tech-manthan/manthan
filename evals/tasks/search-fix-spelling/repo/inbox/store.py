def save(db, msg):
    db.append(msg)
    return len(db)
