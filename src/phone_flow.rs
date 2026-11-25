//! One switch operation coordinates BlueZ, CarPlay admission, and the selected pairing slot.
use crate::bluetooth::{Manager,PairOutcome};
use f50_server::{Hub, diag::diag};
use std::sync::atomic::Ordering;
use std::{sync::Arc, time::Duration};
/// A newer phone selection (switch, disconnect, new pairing) replaced this operation.
pub(crate) const SUPERSEDED: &str = "此操作已被新的手机选择替代";
/// One connection attempt. Automatic recovery applies this to the entire operation.
pub(crate) const CONNECT_ATTEMPT: Duration = Duration::from_secs(35);
fn current(hub: &Hub, epoch: u64) -> crate::RuntimeResult<()> {
    if hub.phones.is_current(epoch) {
        Ok(())
    } else {
        Err(SUPERSEDED.into())
    }
}
pub(crate) async fn wait_current(hub: &Hub, epoch: u64, delay: Duration) -> bool {
    tokio::select! {biased;_=hub.phones.changed_since(epoch)=>false,_=tokio::time::sleep(delay)=>hub.phones.is_current(epoch)}
}
pub(crate) async fn invite_locked(manager: &Manager, hub: &Hub, epoch: u64) -> crate::RuntimeResult<()> {
    current(hub, epoch)?;
    let result = tokio::select! {biased;_=hub.phones.changed_since(epoch)=>Err(SUPERSEDED.into()),r=manager.connect()=>{current(hub,epoch)?;r}};
    let selection = hub.phones.snapshot();
    if selection.epoch == epoch && result.as_ref().is_err_and(|e|e.to_string().contains("br-connection-key-missing")) {
        hub.phones.block_automatic_retry(&selection);
        diag().link_fail("bluetooth","蓝牙绑定密钥不一致，需要重新配对","先在 iPhone 的设置 › 通用 › CarPlay 中忽略此车，再在两端忘记蓝牙设备并重新配对；自动重试已停止。");
    }
    result
}
pub(crate) async fn stop_locked(manager: &Manager, hub: &Hub, epoch: u64) -> crate::RuntimeResult<()> {
    current(hub, epoch)?;
    tokio::time::timeout(Duration::from_secs(8), manager.quiesce(epoch))
        .await
        .map_err(|_| "旧手机的蓝牙连接未能及时结束，请重试")??;
    tokio::time::timeout(Duration::from_secs(3), async {
        while hub.has_phone_session() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| "旧手机的 CarPlay 会话未能及时结束，请重试")?;
    current(hub, epoch)
}
pub(crate) fn pause_selection(manager: &Manager, hub: &Hub) -> crate::RuntimeResult<u64> {
    let epoch = hub.pause_phone()?;
    manager.supersede_new_pairing(None);
    Ok(epoch)
}
pub async fn pair_new(manager: &Arc<Manager>, hub: &Hub) -> crate::RuntimeResult<()> {
    let epoch = pause_selection(manager, hub)?;
    open_pairing(manager, hub, epoch).await
}
pub(crate) async fn open_pairing(manager: &Arc<Manager>, hub: &Hub, epoch: u64) -> crate::RuntimeResult<()> {
    let _guard = hub.phones.operation.lock().await;
    stop_locked(manager, hub, epoch).await?;
    manager.open().await?;
    current(hub, epoch)?;
    diag().link_begin();
    diag().link_step(
        "bluetooth",
        "active",
        "正在扫描附近设备；在列表选择 iPhone，或从 iPhone 蓝牙选择 cowplay",
    );
    diag().event(
        "info",
        "bt",
        "已结束旧手机连接，打开新手机配对窗口（保留原配对）",
    );
    Ok(())
}
pub async fn pair_device(manager:&Arc<Manager>, hub:&Arc<Hub>, device:&str, generation:u64) -> crate::RuntimeResult<()> {
    let epoch=hub.phones.epoch();
    let _guard=hub.phones.operation.lock().await;
    current(hub,epoch)?;
    let stopped=manager.prepare_pair(device,generation).await?;
    current(hub,epoch)?;
    start_pairing(manager,hub,device,generation,stopped,epoch);
    Ok(())
}
pub(crate) fn start_pairing(manager:&Arc<Manager>, hub:&Arc<Hub>, device:&str, generation:u64, stopped:tokio::sync::watch::Receiver<bool>, epoch:u64) {
    let manager=manager.clone();
    let hub=hub.clone();
    let device=device.to_owned();
    tokio::spawn(async move {
        if !hub.phones.is_current(epoch) { return; }
        let result=manager.pair(&device,generation,stopped).await;
        finish_pairing_result(&manager,&hub,&device,generation,epoch,result).await;
    });
}
pub(crate) async fn finish_pairing_result(manager:&Arc<Manager>, hub:&Arc<Hub>, device:&str, generation:u64, epoch:u64, result:crate::RuntimeResult<PairOutcome>) {
        if !hub.phones.is_current(epoch) { return; }
        let Some(fresh)=manager.pairing_outcome(device,epoch,generation) else { return; };
        match result {
            // Keep the original epoch: a late Pair reply cannot override a newer selection.
            Ok(PairOutcome::WaitingForPhone) => return,
            Ok(PairOutcome::Paired) if fresh => connect_paired(&manager,&hub,&device,epoch).await,
            Ok(PairOutcome::Paired) => {}
            Err(_) if fresh => {
                diag().event("warn","bt","蓝牙绑定已保存；原配对请求未完成，继续已有配对的 CarPlay 连接恢复");
                connect_paired(&manager,&hub,&device,epoch).await;
            }
            Err(error) if hub.phones.is_current(epoch) && manager.status().pairing_error.is_some() => {
                let hint=if manager.fresh_pairing().as_deref()==Some(device) {
                    "配对记录已保留；点“重新连接”，或在 iPhone 列表里选择这台手机。"
                }else{"保持 iPhone 的设置 › 蓝牙页面打开，重新扫描后重试。"};
                diag().link_fail("bluetooth",error.to_string(),hint);
            }
            _=>{}
        }
        // Pair may record the bond and still fail (e.g. a late agent Cancel); never leave the guard set.
        manager.finish_pairing_attempt(device,epoch,generation);
}
/// An iPhone that paired from its own Bluetooth settings is invited exactly like an outgoing Pair.
pub async fn connect_new_pairing(manager:&Arc<Manager>, hub:&Arc<Hub>, device:&str, epoch:u64) {
    diag().event("info","bt","新 iPhone 配对完成，正在邀请它连接 CarPlay");
    connect_paired(manager,hub,device,epoch).await;
}
async fn connect_paired(manager:&Arc<Manager>, hub:&Arc<Hub>, device:&str, epoch:u64) {
    // Outgoing Pair already released its old SDP; an incoming bond can keep its ACL.
    let result = async {
        current(hub, epoch)?;
        manager.validate_phone(device).await?;
        let _guard = hub.phones.operation.lock().await;
        current(hub, epoch)?;
        if manager.fresh_pairing().as_deref() != Some(device) { return Err(SUPERSEDED.into()); }
        manager.close_completed_pairing(device, epoch).await?;
        current(hub, epoch)?;
        let candidate = hub.phones.prepare(device)?;
        hub.phones.select(candidate, epoch, || manager.select_phone(device, epoch))?;
        diag().link_begin();
        diag().link_step("bluetooth", "active", "配对已保存，正在连接这部 iPhone 的 CarPlay…");
        invite_with_retry(manager, hub, epoch).await
    }.await;
    if let Err(error)=result {
        if hub.phones.is_current(epoch) && hub.phones.automatic_retry_allowed() && !error.to_string().contains(SUPERSEDED) && manager.selected_phone().as_deref()==Some(device) {
            diag().link_fail("bluetooth",format!("配对成功，本次连接未完成：{error}"),"配对已保留，将自动重试；也可手动停止或重新连接。");
        }
    }
    manager.finish_new_pairing(device,epoch);
}
pub(crate) fn check_pairing_cancellation(manager: &Manager, hub: &Hub, generation: u64) -> crate::RuntimeResult<()> {
    let status=manager.status();
    // A stale page may cancel only the window it displayed, never a newer window or session.
    let unfinished=status.open||matches!(status.phase,"Waiting"|"Confirm"|"Pairing")||manager.fresh_pairing().is_some()||status.pairing_error.is_some();
    if status.generation!=generation||hub.has_phone_session()||!unfinished {
        return Err("配对状态已变化，当前连接未改动；请刷新后重试".into());
    }
    Ok(())
}
pub async fn cancel_pairing(manager:&Manager,hub:&Hub,generation:u64)->crate::RuntimeResult<u64> {
    cancel_pairing_with(manager, hub, generation, |epoch| Ok(hub.pause_phone_if_current(epoch)?)).await
}
pub(crate) async fn cancel_pairing_with(
    manager: &Manager, hub: &Hub, generation: u64, claim: impl FnOnce(u64) -> crate::RuntimeResult<u64>,
) -> crate::RuntimeResult<u64> {
    let observed_epoch = hub.phones.epoch();
    let _guard = hub.phones.operation.lock().await;
    check_pairing_cancellation(manager, hub, generation)?;
    let epoch = claim(observed_epoch)?;
    manager.supersede_new_pairing(None);
    stop_locked(manager,hub,epoch).await?;
    Ok(epoch)
}
pub async fn disconnect(manager: &Manager, hub: &Hub) -> crate::RuntimeResult<()> {
    let epoch = pause_selection(manager, hub)?;
    disconnect_selection(manager, hub, epoch).await
}
pub(crate) async fn disconnect_selection(manager: &Manager, hub: &Hub, epoch: u64) -> crate::RuntimeResult<()> {
    let _guard = hub.phones.operation.lock().await;
    stop_locked(manager, hub, epoch).await?;
    diag().link_step("bluetooth", "idle", "手机已断开；可从已保存手机中选择连接");
    diag().link_step("carplay", "idle", "手机已断开，配对已保留");
    Ok(())
}
pub async fn reset_adapter(manager: &Manager, hub: &Hub) -> crate::RuntimeResult<()> {
    manager.supersede_new_pairing(None);
    let epoch = hub.pause_phone()?;
    let _guard = hub.phones.operation.lock().await;
    stop_locked(manager, hub, epoch).await?;
    manager.reset_adapter().await?;
    current(hub, epoch)
}
pub async fn connect(
    manager: &Arc<Manager>,
    hub: &Arc<Hub>,
    device: Option<&str>,
) -> crate::RuntimeResult<()> {
    let entry = hub.phones.epoch();
    let prepared: crate::RuntimeResult<_> = async {
        if device.is_none() && (manager.pairing_open() || !hub.phones.snapshot().admission) {
            return Err("请先完成当前配对，或在手机连接页选择要连接的手机".into());
        }
        let device = device.map(str::to_owned).or_else(|| manager.selected_phone())
            .ok_or("还没有保存的手机，请先配对新 iPhone")?;
        manager.validate_phone(&device).await?;
        let epoch = begin_connect(manager, hub, &device, entry)?;
        Ok((device, epoch))
    }.await;
    match prepared {
        Ok((device, Some(epoch))) => finish_connect(manager, hub, &device, epoch).await,
        Ok((_, None)) => Ok(()),
        Err(error) => {
            if hub.phones.is_current(entry) { report_connect_error(&error.to_string(), false); }
            Err(error)
        }
    }
}

/// Claim the validated target before queuing its Bluetooth work.
pub(crate) fn begin_connect(manager: &Manager, hub: &Hub, device: &str, expected: u64) -> crate::RuntimeResult<Option<u64>> {
    let selection = hub.phones.snapshot();
    if selection.epoch != expected {
        return Err(SUPERSEDED.into());
    }
    if selection.admission && selection.device.as_deref() == Some(device)
        && manager.selected_phone().as_deref() == Some(device) && hub.phone_verified.load(Ordering::Acquire) {
        return Ok(None);
    }
    let epoch = hub.pause_phone_if_current(expected)?;
    manager.supersede_new_pairing(Some(device));
    Ok(Some(epoch))
}

pub(crate) async fn finish_connect(manager: &Manager, hub: &Hub, device: &str, epoch: u64) -> crate::RuntimeResult<()> {
    let result = async {
        let _guard = hub.phones.operation.lock().await;
        stop_locked(manager, hub, epoch).await?;
        let candidate = hub.phones.prepare(device)?;
        hub.phones.select(candidate, epoch, || manager.select_phone(device, epoch))?;
        diag().link_begin();
        diag().link_step("bluetooth", "active", "正在连接所选 iPhone…");
        let result = invite_with_retry(manager, hub, epoch).await;
        current(hub, epoch)?;
        result
    }.await;
    if let Err(error) = &result && hub.phones.is_current(epoch) {
        report_connect_error(&error.to_string(), true);
    }
    result
}

pub(crate) fn report_connect_error(text: &str, selection_changed: bool) {
    if text.contains(SUPERSEDED) { return; }
    let (title, hint) = if text.contains("br-connection-key-missing") {
        ("蓝牙绑定密钥不一致，需要重新配对".into(), "先在 iPhone 的设置 › 通用 › CarPlay 中忽略此车，再在两端忘记蓝牙设备并重新配对；自动重试已停止。")
    } else {
        let title = if text.contains("Timeout") || text.contains("timed out") {
            "所选 iPhone 没有响应蓝牙连接，请确认手机已解锁且蓝牙已开启".into()
        } else {
            format!("连接所选手机未完成：{text}")
        };
        (title, "确认手机在附近后重试；也可以选择另一部已保存手机或配对新 iPhone。")
    };
    if selection_changed {
        diag().link_fail("bluetooth", title, hint);
    } else {
        diag().link_command_rejected(title, hint);
    }
}

async fn invite_with_retry(manager:&Manager, hub:&Hub, epoch:u64) -> crate::RuntimeResult<()> {
    let mut result = invite_locked(manager, hub, epoch).await;
    for _ in 0..2 {
        if !result
            .as_ref()
            .is_err_and(|e| e.to_string().contains("without an RFCOMM channel"))
        {
            break;
        }
        if !wait_current(hub, epoch, Duration::from_millis(2500)).await {
            return current(hub, epoch);
        }
        result = invite_locked(manager, hub, epoch).await;
    }
    result
}
