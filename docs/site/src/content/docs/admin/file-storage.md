---
title: Upload storage
description: Keep uploaded files in an S3-compatible bucket - AWS S3, Cloudflare R2, Backblaze B2, MinIO or Garage - with step-by-step set-up for each.
sidebar:
  order: 26
---

Files that people upload (`/v1/files`, attachments in the chat) are kept in the server's data
folder by default (`files.store = "local"`, under `data/files`). Use a bucket instead when you run
[several servers](../several-servers/), when the data folder's disk is small, or to keep uploads
apart from the server.

Only the bytes go to the bucket. Their names, owners and expiry stay in the database. Objects are
named after the file id (`<prefix><id>`), never after the uploaded file name, and the bucket must
stay private: Manthan serves every download itself, after checking who asks.

## What the server needs

```toml
[files]
store = "s3"

[files.s3]
bucket = "manthan-uploads"
region = "eu-central-1"
endpoint = ""            # empty for AWS; the provider's S3 endpoint otherwise
path_style = false       # true for MinIO, Garage and most other servers
prefix = ""              # e.g. "manthan/" to share a bucket
access_key_id = "<access key id>"
secret_access_key_file = "/etc/manthan/s3-secret"
```

The secret goes in a file (mode 0600) or the environment variable
`MANTHAN_FILES__S3__SECRET_ACCESS_KEY`, never in `manthan.toml`. With `access_key_id` empty the
server uses `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN` from its
environment instead.

The key needs only these permissions on the bucket: **put, get and delete objects**, and **abort
multipart uploads**. It never lists, creates or deletes buckets. Files up to 8 MiB go up in one
request; larger ones as a multipart upload in 8 MiB parts, aborted if the upload fails or passes
`files.max_bytes`.

All the settings are in the [settings reference](../../reference/settings/). After a change,
restart the server and run `doctor`: its **bucket** check writes, reads back and deletes one small
object named `manthan-check-…`.

Moving from `local` to `s3` does not move existing files: copy `data/files/*/*` into the bucket
under `<prefix><file name>` first (the file name is the id), for example with
`aws s3 cp --recursive` or `rclone copy`, keeping only the last path part.

Also add a **lifecycle rule** that removes incomplete multipart uploads after one day. It cleans
up after an upload whose abort never reached the bucket (for example when the server was killed).

## AWS S3

1. In the AWS console open **S3** > **Create bucket**. Pick a name (`manthan-uploads`) and the
   region closest to your servers. Keep **Block all public access** on, and **Bucket owner
   enforced** for object ownership. Default encryption (SSE-S3) is fine.
2. Open the bucket > **Management** > **Create lifecycle rule**: name it `abort-uploads`, apply to
   all objects, and tick **Delete expired object delete markers or incomplete multipart uploads**
   with **Incomplete multipart uploads: 1 day**.
3. **IAM** > **Policies** > **Create policy** > JSON:

   ```json
   {
     "Version": "2012-10-17",
     "Statement": [{
       "Effect": "Allow",
       "Action": ["s3:PutObject", "s3:GetObject", "s3:DeleteObject", "s3:AbortMultipartUpload"],
       "Resource": "arn:aws:s3:::manthan-uploads/*"
     }]
   }
   ```

   Name it `manthan-uploads`.
4. **IAM** > **Users** > **Create user** `manthan-server`, attach the policy, then **Security
   credentials** > **Create access key** > *Application running outside AWS*. Copy the access key
   id and the secret.

   On EC2 or ECS use an instance or task role with the same policy instead: leave
   `access_key_id` empty and give the server the role's `AWS_*` variables.
5. Config:

   ```toml
   [files.s3]
   bucket = "manthan-uploads"
   region = "eu-central-1"
   access_key_id = "AKIA..."
   secret_access_key_file = "/etc/manthan/s3-secret"
   ```

## Cloudflare R2

1. In the Cloudflare dashboard open **R2 Object Storage** > **Create bucket**. Name it
   `manthan-uploads`; location *Automatic*. Leave **Public access** off.
2. Bucket > **Settings** > **Object lifecycle rules** > **Add rule**: abort incomplete multipart
   uploads after 1 day.
3. **R2** > **Manage API tokens** > **Create API token**: permission **Object Read & Write**,
   **Apply to specific buckets only** > `manthan-uploads`. Create it and copy the **Access Key ID**
   and **Secret Access Key** (shown once), and the account's S3 endpoint
   `https://<account id>.r2.cloudflarestorage.com`.
4. Config:

   ```toml
   [files.s3]
   bucket = "manthan-uploads"
   region = "auto"
   endpoint = "https://<account id>.r2.cloudflarestorage.com"
   path_style = true
   access_key_id = "<access key id>"
   secret_access_key_file = "/etc/manthan/s3-secret"
   ```

   For a bucket in the EU jurisdiction the endpoint is
   `https://<account id>.eu.r2.cloudflarestorage.com`.

## Backblaze B2

1. In Backblaze open **B2 Cloud Storage** > **Buckets** > **Create a Bucket**: name
   `manthan-uploads`, **Private**, default encryption on. Note the bucket's **Endpoint**, for
   example `s3.us-west-004.backblazeb2.com`; the part after `s3.` and before `.backblazeb2.com`
   is the region.
2. Bucket > **Lifecycle Settings**: *Keep only the last version of the file* (Manthan never
   overwrites a file, so this only cleans up). Incomplete large files are removed by B2 itself.
3. **Application Keys** > **Add a New Application Key**: name `manthan-server`, **Allow access to
   Bucket(s)**: `manthan-uploads`, **Type of Access**: *Read and Write*. Copy the **keyID** and the
   **applicationKey** (shown once). The master key does not work with the S3 API.
4. Config:

   ```toml
   [files.s3]
   bucket = "manthan-uploads"
   region = "us-west-004"
   endpoint = "https://s3.us-west-004.backblazeb2.com"
   access_key_id = "<keyID>"
   secret_access_key_file = "/etc/manthan/s3-secret"   # the applicationKey
   ```

## MinIO

For a bucket on your own machines. On the MinIO host, with the `mc` client:

```bash
mc alias set local http://127.0.0.1:9000 <root user> <root password>
mc mb local/manthan-uploads
cat > manthan-policy.json <<'EOF'
{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
 "Action":["s3:PutObject","s3:GetObject","s3:DeleteObject","s3:AbortMultipartUpload"],
 "Resource":["arn:aws:s3:::manthan-uploads/*"]}]}
EOF
mc admin policy create local manthan-uploads manthan-policy.json
mc admin user add local manthan-server '<a long secret>'
mc admin policy attach local manthan-uploads --user manthan-server
```

Config (the user name is the access key, its secret the secret key):

```toml
[files.s3]
bucket = "manthan-uploads"
region = "us-east-1"                       # MinIO's default region
endpoint = "https://minio.internal:9000"   # http:// only for 127.0.0.1 / localhost
path_style = true
access_key_id = "manthan-server"
secret_access_key_file = "/etc/manthan/s3-secret"
```

MinIO removes incomplete multipart uploads itself after 24 hours (`api stale_uploads_expiry`), so
no lifecycle rule is needed. The server refuses a plain `http://` endpoint unless it is on the same machine, so put MinIO
behind TLS (its `certs` folder, or a proxy) when the servers are elsewhere.

## Garage

[Garage](https://garagehq.deuxfleurs.fr) is a small S3 server for self-hosting. With a running
cluster (its `s3_region` in `garage.toml`, default `garage`):

```bash
garage bucket create manthan-uploads
garage key create manthan-server          # prints the Key ID and the Secret key
garage bucket allow --read --write manthan-uploads --key manthan-server
```

Garage 0.9 and newer accept the lifecycle rule through the S3 API, for example with the AWS CLI
pointed at Garage:

```bash
aws --endpoint-url https://garage.internal:3900 s3api put-bucket-lifecycle-configuration \
  --bucket manthan-uploads --lifecycle-configuration \
  '{"Rules":[{"ID":"abort-uploads","Status":"Enabled","Filter":{"Prefix":""},"AbortIncompleteMultipartUpload":{"DaysAfterInitiation":1}}]}'
```

Config:

```toml
[files.s3]
bucket = "manthan-uploads"
region = "garage"                            # the s3_region of garage.toml
endpoint = "https://garage.internal:3900"    # http:// only for 127.0.0.1 / localhost
path_style = true
access_key_id = "GK..."
secret_access_key_file = "/etc/manthan/s3-secret"
```

## When something fails

`doctor` and the server log name the S3 error code, never the key or the bucket's contents:

| Code | Usual cause |
|---|---|
| `SignatureDoesNotMatch` | wrong secret, or `region` does not match the bucket's |
| `InvalidAccessKeyId` | wrong `access_key_id`, or a key from another account or provider |
| `AccessDenied` | the key may not put, get or delete in this bucket (or under this `prefix`) |
| `NoSuchBucket` | wrong `bucket`, or virtual-host style on a server that needs `path_style = true` |
| `PermanentRedirect`, `301` | the bucket is in another region: fix `region` |
| `cannot connect`, `timed out` | wrong `endpoint`, firewall, or TLS problems |
