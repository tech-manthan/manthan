import os

PORT = int(os.environ.get("APP_PORT", "8000"))
SECRET = os.getenv("APP_SECRET_KEY")
