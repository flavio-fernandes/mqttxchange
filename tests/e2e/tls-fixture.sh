#!/bin/sh
# Runtime fixture only: never display keys, certificates or random credentials.
set -eu
umask 077
cd /fixtures
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 1 -subj /CN=e2e-ca >/dev/null 2>&1
openssl req -x509 -newkey rsa:2048 -nodes -keyout wrong-ca.key -out wrong-ca.pem -days 1 -subj /CN=e2e-wrong-ca >/dev/null 2>&1
for role in server client; do
    openssl req -new -newkey rsa:2048 -nodes -keyout "$role.key" -out "$role.csr" -subj "/CN=$role.invalid" >/dev/null 2>&1
    if [ "$role" = server ]; then
        printf 'subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n' > extensions
    else
        printf 'extendedKeyUsage=clientAuth\n' > extensions
    fi
    openssl x509 -req -in "$role.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -out "$role.pem" -days 1 -extfile extensions >/dev/null 2>&1
done
# Mosquitto drops uid. Only disposable leaf material must be readable by that uid.
chmod 644 ca.pem wrong-ca.pem server.pem server.key client.pem client.key
