FROM python:3.12-slim-trixie

# The installer requires curl (and certificates) to download the release archive
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates


WORKDIR /app

# 先复制依赖声明文件，利用 Docker 缓存层机制
# 只要这几个文件不改变，后续的 uv sync 就会命中缓存，大大加速构建
COPY pyproject.toml uv.toml .python-version ./

# 安装依赖（不安装项目本身）
# --no-dev: 不安装开发环境依赖(如 pytest, black 等)
# --no-install-project: 仅安装 pyproject.toml 中的 dependencies，不安装当前项目代码
RUN --mount=type=cache,target=/root/.cache/uv \
    uv sync -v --no-dev --no-install-project

# 复制源代码到构建目录
COPY . .

# 安装项目自身（即 pyproject.toml 中定义的当前 project）
# 缓存挂在 /root/.cache/uv 上，不会落在镜像层里，无需额外清理
RUN --mount=type=cache,target=/root/.cache/uv \
    uv sync -v --no-dev --no-editable

# ========================================================
# 阶段2: 生产镜像 (最终运行的环境，追求精简)
# ========================================================


WORKDIR /app

# 设置 Python 包下载源的环境变量
ENV UV_INDEX_URL=https://mirrors.cloud.tencent.com/pypi/simple

# 创建普通用户和用户组
# -r: 创建系统用户/组；-d: 指定家目录；-s: 指定 shell
RUN groupadd -r myuser && useradd -r -g myuser -d /app -s /bin/bash myuser

# 提前创建 /data 目录并授权
# 防止应用运行时因权限不足无法写入日志或挂载数据
RUN mkdir -p /data  && chown -R myuser:myuser /data

# 复制 crabscheduler-agent 可执行文件到 /usr/local/bin
COPY --from=ghcr.io/lijc210/crabscheduler-agent:latest /crabscheduler-agent /usr/local/bin

# 设置执行权限
RUN chmod +x /usr/local/bin/jiascheduler-agent

# 从构建阶段(阶段1)复制应用代码和 .venv 虚拟环境
# --chown: 确保复制过来的文件所有者也是 myuser
COPY --from=dependency-installer --chown=myuser:myuser /app /app

# 设置环境变量
# 将虚拟环境的 bin 目录加入 PATH，这样直接输入 python/uv 就能执行虚拟环境内的命令
ENV PATH="/app/.venv/bin:$PATH"
# 设置 Python 模块搜索路径，确保项目代码能被正确 import
ENV PYTHONPATH="/app"
# 设置时区
ENV TZ=Asia/Shanghai

# 切换到非root用户
# 安全最佳实践，防止容器内进程拥有 root 权限
USER myuser

# 健康检查配置
# --interval=30s: 每30秒检查一次
# --timeout=3s: 超时时间3秒
# --start-period=10s: 容器启动后10秒内不计入失败次数
# --retries=3: 连续失败3次则标记为 unhealthy
HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 \
    CMD curl -f http://localhost:${APP_PORT:-8080}/ || exit 1

# 启动命令
# python -u: 关闭 Python 的输出缓冲(unbuffered)，确保 print 和日志实时输出到 docker logs
CMD ["python", "-u", "main.py"]

# bash调试用：启动一个简单的 HTTP 服务器用于测试网络和端口映射
# CMD ["python", "-m", "http.server", "8080"]
