# The synthetic web demo, Linux/amd64. Built from a dist directory made beside
# this file (see README.md): `dist/quantsdig`, `dist/web/`, `dist/BUILD_ID`, `dist/demo/` (the
# invented stocks) and `dist/samples/features/`.
# ubuntu:24.04 because the release is built on glibc 2.39.
FROM ubuntu:24.04
RUN apt-get update \
 && apt-get install -y --no-install-recommends tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --no-create-home demo
COPY dist/ /opt/quantsdig/
COPY entrypoint.sh /opt/entrypoint.sh
ENV PORT=8080
# Not root: the Service writes only its home under /tmp.
USER demo
EXPOSE 8080
# tini as PID 1, so that the SIGTERM of `docker stop` and Cloud Run reaches the Service.
ENTRYPOINT ["/usr/bin/tini", "--", "/opt/entrypoint.sh"]
