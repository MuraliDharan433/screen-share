# Build from the repository root: docker build -f server/Dockerfile .
FROM node:22-slim AS web
WORKDIR /app/webapp
COPY webapp/package.json webapp/package-lock.json ./
RUN npm ci
COPY webapp/ ./
RUN npm run build

FROM node:22-slim
ENV NODE_ENV=production PRC_TRUST_PROXY=1
WORKDIR /app/server
COPY server/package.json server/package-lock.json ./
RUN npm ci --omit=dev
COPY server/src ./src
COPY server/tsconfig.json ./
COPY server/hosted-downloads ./downloads
COPY --from=web /app/server/public ./public
RUN mkdir data && chown node:node data
USER node
CMD ["node", "--import", "tsx", "src/index.ts"]
