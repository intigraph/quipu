# MCP image base

CI and release packaging use this directory's Dockerfile and the same Debian
`trixie-slim` base, pinned by digest. The `BASE_IMAGE` default in the Dockerfile,
`public.ecr.aws/docker/library/debian:trixie-slim@sha256:a29215f6…`, is the
digest's only home. `scripts/ci/oci-base.sh` reads it, refuses a default that is
not pinned by digest, pulls that digest from `mirror.gcr.io/library/debian` or
ECR Public, and tags it locally. CI and the release both build `FROM` that local
tag, so the image CI smoke-tests and the image a release ships share the same
base bytes.

Docker [publishes its official images on ECR Public](https://www.docker.com/blog/news-from-aws-reinvent-docker-official-images-on-amazon-ecr-public/).
AWS [supports anonymous pulls](https://docs.aws.amazon.com/AmazonECR/latest/public/public-gallery.html).
The mirror fallback exists because anonymous pulls ran out of quota on shared
runners (Docker Hub's pull limit, then ECR Public's "429 Data limit exceeded").
No registry secret is needed.

A registry probe on 2026-10-09 found byte-identical Docker Hub and ECR Public
image indexes and `linux/amd64` manifests for the tag:

- Index: `sha256:a29215f6a35e51e22adffa17f89e9d2ef06214e64a2bad10d765c46aea49f11f`
- AMD64: `sha256:918311b7b6c4c6f68b232ba516584925f6c78ad82b6fd534b98979df6438e483`

The index digest is the one the Dockerfile pins. Updates to the `trixie-slim`
tag do not reach the image on their own: bump the base by changing the digest in
the Dockerfile, and the normal image smoke must pass.

The CI `Extended feature surfaces` job builds the image from its own binaries
and runs `scripts/ci/mcp-stdio-smoke.py`. The release `MCP Registry` workflow
uses the same Dockerfile and smoke with checksum-verified release binaries.
A failed pull, build, startup or persistence check fails the workflow.

The image runs as the unprivileged `quipu` user (UID 10001). Mount a writable
volume at `/data` and reuse it across container replacements to retain the
database and signing key. For example, pass `-v quipu-data:/data` to
`docker run`.
