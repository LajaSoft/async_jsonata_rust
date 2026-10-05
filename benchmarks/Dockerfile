FROM node:26-bookworm-slim
WORKDIR /opt/benchmark
COPY package.json package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci
ENV NODE_PATH=/opt/benchmark/node_modules
WORKDIR /workspace
CMD ["node", "benchmarks/run.cjs"]
