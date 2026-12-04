FROM coturn/coturn:4.7

COPY entrypoint.sh /usr/local/bin/chat-isen-coturn-entrypoint
COPY turnserver.conf.tmpl /etc/coturn/turnserver.conf.tmpl
RUN chmod 0755 /usr/local/bin/chat-isen-coturn-entrypoint
ENTRYPOINT ["/usr/local/bin/chat-isen-coturn-entrypoint"]
