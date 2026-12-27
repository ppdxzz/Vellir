FROM nginx:1.27-alpine

ENV PORT=8080
ENV NGINX_ENVSUBST_FILTER=^PORT$

COPY nginx.conf.template /etc/nginx/templates/default.conf.template
COPY index.html styles.css app.js /usr/share/nginx/html/
COPY assets/ /usr/share/nginx/html/assets/

EXPOSE 8080
