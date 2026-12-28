use crate::models::{DiskPartition, MetricSample};
use chrono::Utc;

/// 单次 SSH 执行的聚合采集命令：1 次请求完成所有核心指标采样。
pub const METRICS_COLLECT_CMD: &str = r#"sh -c '
echo "__CPU1__"; head -n 1 /proc/stat
echo "__NET1__"; cat /proc/net/dev
sleep 0.25
echo "__CPU2__"; head -n 1 /proc/stat
echo "__NET2__"; cat /proc/net/dev
echo "__LOAD__"; cat /proc/loadavg
echo "__MEM__"; cat /proc/meminfo
echo "__UPTIME__"; cat /proc/uptime
echo "__DF__"; df -P -B1 2>/dev/null || df -P -k
echo "__END__"
'"#;

#[derive(Debug, Default)]
struct CpuStat {
    total: u64,
    idle_all: u64,
}

fn parse_cpu_line(line: &str) -> Option<CpuStat> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 5 || !parts[0].starts_with("cpu") {
        return None;
    }
    let nums: Vec<u64> = parts[1..].iter().filter_map(|s| s.parse::<u64>().ok()).collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3];
    let iowait = *nums.get(4).unwrap_or(&0);
    let total: u64 = nums.iter().sum();
    Some(CpuStat {
        total,
        idle_all: idle + iowait,
    })
}

fn parse_net_bytes(block: &str) -> (u64, u64) {
    let mut rx_sum = 0u64;
    let mut tx_sum = 0u64;
    for line in block.lines() {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface == "lo"
            || iface.starts_with("docker")
            || iface.starts_with("veth")
            || iface.starts_with("br-")
        {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() >= 9 {
            let rx = cols[0].parse::<u64>().unwrap_or(0);
            let tx = cols[8].parse::<u64>().unwrap_or(0);
            rx_sum = rx_sum.saturating_add(rx);
            tx_sum = tx_sum.saturating_add(tx);
        }
    }
    (rx_sum, tx_sum)
}

fn extract_section<'a>(raw: &'a str, start: &str, end: &str) -> &'a str {
    let Some(s) = raw.find(start) else {
        return "";
    };
    let after = &raw[s + start.len()..];
    if let Some(e) = after.find(end) {
        after[..e].trim()
    } else {
        after.trim()
    }
}

/// 解析聚合采样输出为 MetricSample。
pub fn parse_metrics_output(server_id: i64, raw: &str) -> Result<MetricSample, String> {
    if !raw.contains("__CPU1__") || !raw.contains("__MEM__") {
        return Err("采集输出格式异常，未找到 /proc 指标段落".to_string());
    }

    let cpu1_block = extract_section(raw, "__CPU1__", "__NET1__");
    let net1_block = extract_section(raw, "__NET1__", "__CPU2__");
    let cpu2_block = extract_section(raw, "__CPU2__", "__NET2__");
    let net2_block = extract_section(raw, "__NET2__", "__LOAD__");
    let load_block = extract_section(raw, "__LOAD__", "__MEM__");
    let mem_block = extract_section(raw, "__MEM__", "__UPTIME__");
    let uptime_block = extract_section(raw, "__UPTIME__", "__DF__");
    let df_block = extract_section(raw, "__DF__", "__END__");

    // 1. CPU %
    let cpu_pct = match (
        cpu1_block.lines().next().and_then(parse_cpu_line),
        cpu2_block.lines().next().and_then(parse_cpu_line),
    ) {
        (Some(c1), Some(c2)) => {
            let dt = c2.total.saturating_sub(c1.total);
            let di = c2.idle_all.saturating_sub(c1.idle_all);
            if dt > 0 {
                let busy = dt.saturating_sub(di) as f64;
                ((busy / dt as f64) * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            }
        }
        _ => 0.0,
    };

    // 2. Network RX/TX bps (间隔 0.25s => 乘 4)
    let (rx1, tx1) = parse_net_bytes(net1_block);
    let (rx2, tx2) = parse_net_bytes(net2_block);
    let net_rx_bps = rx2.saturating_sub(rx1).saturating_mul(4);
    let net_tx_bps = tx2.saturating_sub(tx1).saturating_mul(4);

    // 3. Loadavg
    let load_parts: Vec<&str> = load_block.split_whitespace().collect();
    let load_1m = load_parts.first().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let load_5m = load_parts.get(1).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let load_15m = load_parts.get(2).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);

    // 4. Meminfo (单位 KiB -> Bytes)
    let mut mem_total_kb = 0u64;
    let mut mem_avail_kb = 0u64;
    let mut mem_free_kb = 0u64;
    let mut buffers_kb = 0u64;
    let mut cached_kb = 0u64;
    let mut swap_total_kb = 0u64;
    let mut swap_free_kb = 0u64;
    let mut has_avail = false;

    for line in mem_block.lines() {
        let mut split = line.split_whitespace();
        let Some(key) = split.next() else { continue };
        let val = split.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        match key {
            "MemTotal:" => mem_total_kb = val,
            "MemAvailable:" => {
                mem_avail_kb = val;
                has_avail = true;
            }
            "MemFree:" => mem_free_kb = val,
            "Buffers:" => buffers_kb = val,
            "Cached:" => cached_kb = val,
            "SwapTotal:" => swap_total_kb = val,
            "SwapFree:" => swap_free_kb = val,
            _ => {}
        }
    }
    let effective_avail_kb = if has_avail {
        mem_avail_kb
    } else {
        mem_free_kb.saturating_add(buffers_kb).saturating_add(cached_kb)
    };
    let mem_used_kb = mem_total_kb.saturating_sub(effective_avail_kb);
    let mem_total_bytes = mem_total_kb.saturating_mul(1024);
    let mem_used_bytes = mem_used_kb.saturating_mul(1024);
    let mem_pct = if mem_total_kb > 0 {
        ((mem_used_kb as f64 / mem_total_kb as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let swap_total_bytes = swap_total_kb.saturating_mul(1024);
    let swap_used_bytes = swap_total_kb.saturating_sub(swap_free_kb).saturating_mul(1024);

    // 5. Uptime
    let uptime_sec = uptime_block
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|v| v.max(0.0) as u64)
        .unwrap_or(0);

    // 6. Disks (df -P -B1 或 fallback -k)
    let mut disks = Vec::new();
    let mut df_lines = df_block.lines();
    let header = df_lines.next().unwrap_or("");
    let unit_mul: u64 = if header.contains("1024-blocks") { 1024 } else { 1 };
    for line in df_lines {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let fs = cols[0];
        let mount = cols[5..].join(" ");
        if fs == "tmpfs"
            || fs == "devtmpfs"
            || fs == "udev"
            || fs == "overlay"
            || fs == "squashfs"
            || fs.starts_with("/dev/loop")
            || mount.starts_with("/snap")
            || mount.starts_with("/run")
            || mount.starts_with("/sys")
            || mount.starts_with("/proc")
        {
            continue;
        }
        let total_bytes = cols[1].parse::<u64>().unwrap_or(0).saturating_mul(unit_mul);
        let used_bytes = cols[2].parse::<u64>().unwrap_or(0).saturating_mul(unit_mul);
        let avail_bytes = cols[3].parse::<u64>().unwrap_or(0).saturating_mul(unit_mul);
        if total_bytes == 0 {
            continue;
        }
        let pct_str = cols[4].trim_end_matches('%');
        let used_pct = pct_str.parse::<f64>().unwrap_or_else(|_| {
            ((used_bytes as f64 / total_bytes as f64) * 100.0).clamp(0.0, 100.0)
        });
        disks.push(DiskPartition {
            mount,
            filesystem: fs.to_string(),
            total_bytes,
            used_bytes,
            avail_bytes,
            used_pct,
        });
    }
    let disk_max_pct = disks
        .iter()
        .map(|d| d.used_pct)
        .fold(0.0_f64, |acc, v| acc.max(v));

    Ok(MetricSample {
        id: 0,
        server_id,
        ts: Utc::now().timestamp(),
        online: true,
        cpu_pct: (cpu_pct * 10.0).round() / 10.0,
        load_1m,
        load_5m,
        load_15m,
        mem_used_bytes,
        mem_total_bytes,
        mem_pct: (mem_pct * 10.0).round() / 10.0,
        swap_used_bytes,
        swap_total_bytes,
        disk_max_pct: (disk_max_pct * 10.0).round() / 10.0,
        disks,
        net_rx_bps,
        net_tx_bps,
        uptime_sec,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_metrics_output_typical() {
        let sample_raw = r#"
__CPU1__
cpu  1000 0 200 8800 100 0 0 0 0 0
__NET1__
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 10000 10 0 0 0 0 0 0 10000 10 0 0 0 0 0 0
  eth0: 1000000 100 0 0 0 0 0 0 500000 80 0 0 0 0 0 0
docker0: 9999 10 0 0 0 0 0 0 9999 10 0 0 0 0 0 0
__CPU2__
cpu  1200 0 300 9500 100 0 0 0 0 0
__NET2__
    lo: 20000 20 0 0 0 0 0 0 20000 20 0 0 0 0 0 0
  eth0: 1025000 110 0 0 0 0 0 0 510000 90 0 0 0 0 0 0
__LOAD__
0.42 0.35 0.28 1/120 12345
__MEM__
MemTotal:        4000000 kB
MemFree:          500000 kB
MemAvailable:    2000000 kB
SwapTotal:       1000000 kB
SwapFree:         900000 kB
__UPTIME__
86400.50 172800.00
__DF__
Filesystem     1B-blocks        Used   Available Capacity Mounted on
/dev/vda1      42949672960 10737418240 30000000000      25% /
tmpfs           2048000000           0  2048000000       0% /dev/shm
overlay        42949672960 10737418240 30000000000      25% /var/lib/docker/overlay2/abc/merged
__END__
"#;
        let m = parse_metrics_output(1, sample_raw).unwrap();
        assert!(m.online);
        // CPU delta total = 11100 - 10100 = 1000; idle delta = 9600 - 8900 = 700 => 30%
        assert!((m.cpu_pct - 30.0).abs() < 0.2);
        // Net rx diff = 25000 * 4 = 100000; tx diff = 10000 * 4 = 40000
        assert_eq!(m.net_rx_bps, 100000);
        assert_eq!(m.net_tx_bps, 40000);
        assert!((m.mem_pct - 50.0).abs() < 0.1);
        assert_eq!(m.uptime_sec, 86400);
        assert_eq!(m.disks.len(), 1);
        assert_eq!(m.disks[0].mount, "/");
        assert!((m.disk_max_pct - 25.0).abs() < 0.1);
    }
}
