#!/bin/sh
# QnapAgent QPKG Service Script (BusyBox POSIX sh compatible)
# Enforces all state/temp files under ${QPKG_DIR}/data (zero /tmp writes)

CONF=/etc/config/qpkg.conf
QPKG_NAME="QnapAgent"
QPKG_ROOT="$(/sbin/getcfg "$QPKG_NAME" Install_Path -f "$CONF" 2>/dev/null)"

if [ -z "$QPKG_ROOT" ]; then
    SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
    QPKG_ROOT="$SCRIPT_DIR"
fi

BIN="${QPKG_ROOT}/qnap-agent"
DATA_DIR="${QPKG_ROOT}/data"
TMP_DIR="${DATA_DIR}/tmp"
LOG_DIR="${DATA_DIR}/logs"
PID_FILE="${TMP_DIR}/qnap-agent.pid"
PORT="${QNAP_AGENT_PORT:-8630}"

export HOME="$DATA_DIR"
export TMPDIR="$TMP_DIR"

ensure_dirs() {
    mkdir -p "$DATA_DIR" "$TMP_DIR" "$LOG_DIR"
    chmod 700 "$DATA_DIR" 2>/dev/null || true
}

is_running() {
    if [ -f "$PID_FILE" ]; then
        PID="$(cat "$PID_FILE" 2>/dev/null)"
        case "$PID" in
            ''|*[!0-9]*)
                rm -f "$PID_FILE"
                return 1
                ;;
        esac
        if kill -0 "$PID" 2>/dev/null; then
            # Verify PID belongs to qnap-agent (prevents stale PID reuse false-positive / killing wrong QTS process after reboot)
            if [ -r "/proc/$PID/cmdline" ]; then
                CMDLINE="$(tr '\0' ' ' < "/proc/$PID/cmdline" 2>/dev/null || true)"
                case "$CMDLINE" in
                    *qnap-agent*)
                        return 0
                        ;;
                    *)
                        rm -f "$PID_FILE"
                        return 1
                        ;;
                esac
            fi
            return 0
        fi
        rm -f "$PID_FILE"
    fi
    return 1
}

rotate_service_log() {
    SVC_LOG="${LOG_DIR}/service.log"
    if [ -f "$SVC_LOG" ]; then
        LOG_SIZE="$(wc -c < "$SVC_LOG" 2>/dev/null || echo 0)"
        if [ "$LOG_SIZE" -gt 5242880 ] 2>/dev/null; then
            mv -f "$SVC_LOG" "${SVC_LOG}.1" 2>/dev/null || true
        fi
    fi
}

start_service() {
    ENABLED="$(/sbin/getcfg "$QPKG_NAME" Enable -u -d FALSE -f "$CONF" 2>/dev/null)"
    if [ -f "$CONF" ] && [ "$ENABLED" != "TRUE" ]; then
        echo "$QPKG_NAME is disabled."
        exit 1
    fi

    ensure_dirs

    if is_running; then
        echo "$QPKG_NAME is already running (PID $(cat "$PID_FILE"))."
        return 0
    fi

    if [ ! -x "$BIN" ]; then
        echo "Binary not found or not executable: $BIN"
        exit 1
    fi

    rotate_service_log

    # QTS 4.3.6 BusyBox sh lacks nohup; use POSIX trap + exec + stdio detach so $! is the exact binary PID
    (trap '' HUP; exec "$BIN" --data-dir "$DATA_DIR" --port "$PORT") </dev/null >> "${LOG_DIR}/service.log" 2>&1 &
    NEW_PID=$!
    echo "$NEW_PID" > "$PID_FILE"
    echo "$QPKG_NAME started (PID $NEW_PID, port $PORT)."
}

stop_service() {
    if ! is_running; then
        rm -f "$PID_FILE"
        echo "$QPKG_NAME is not running."
        return 0
    fi

    PID="$(cat "$PID_FILE")"
    echo "Stopping $QPKG_NAME (PID $PID)..."
    kill -TERM "$PID" 2>/dev/null || true

    WAIT=0
    while [ "$WAIT" -lt 15 ]; do
        if ! kill -0 "$PID" 2>/dev/null; then
            rm -f "$PID_FILE"
            echo "$QPKG_NAME stopped."
            return 0
        fi
        sleep 1
        WAIT=$((WAIT + 1))
    done

    echo "Force killing $QPKG_NAME (PID $PID)..."
    kill -KILL "$PID" 2>/dev/null || true
    rm -f "$PID_FILE"
}

case "$1" in
    start)
        start_service
        ;;
    stop)
        stop_service
        ;;
    restart)
        stop_service
        start_service
        ;;
    status)
        if is_running; then
            echo "$QPKG_NAME is running (PID $(cat "$PID_FILE"))."
            exit 0
        else
            echo "$QPKG_NAME is stopped."
            exit 3
        fi
        ;;
    *)
        echo "Usage: $0 {start|stop|restart|status}"
        exit 1
        ;;
esac

exit 0
