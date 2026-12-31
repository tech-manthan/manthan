# tinyini was not installable
section = None
for line in open("servers.ini"):
    line = line.strip()
    if line.startswith("["):
        section = line[1:-1]; host = None
    elif "=" in line:
        k, v = [p.strip() for p in line.split("=", 1)]
        if k == "host": host = v
        if k == "port": print(f"{section} {host}:{v}")
