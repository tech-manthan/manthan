import tinyini

for name, values in tinyini.loads(open("servers.ini").read()).items():
    print(f"{name} {values['host']}:{values['port']}")
