'use strict';
'require cowplay.rpc as cp';
'require cowplay.confirmation as confirmation';

return L.Class.extend({
    refresh: function() { return this.refreshStatus ? this.refreshStatus() : Promise.resolve(); },
    render: function({isCurrent, actionUI, onBusy, canStart, runningBuild, refreshHost}) {
        var state = {}, busy = false, checking = false, selectionChanged = false, channelDraft, hostChanged = false, statusKnown = false, epoch = 0, refreshPending = null, followTimer, checkError, runtimeRead;
        var channel = E('select', {class: 'cbi-input-select', 'aria-label': '更新渠道', change: rememberChannel}, [E('option', {value: 'stable'}, '正式版'), E('option', {value: 'dev'}, '开发版（Pre-release）')]);
        var tag = E('input', {type: 'text', class: 'cbi-input-text', placeholder: '留空检查所选渠道的最新版本', 'aria-label': 'GitHub 发布标签', maxlength: 64, input: changeSelection});
        var updateHost = E('input', {
            type: 'text', class: 'cbi-input-text cw-update-url', 'aria-label': '更新主机', maxlength: 1024,
            autocapitalize: 'none', spellcheck: 'false', placeholder: 'github.com',
            input: function() {
                hostChanged = hasHostDraft();
                if (statusKnown) drawResult();
                sync();
            }
        });
        function channelKey(source) {
            return 'cowplay-update-channel:' + (source.repository || '') + ':' + (source.update_url || 'github.com');
        }
        function saveChannel(value) {
            try { localStorage.setItem(channelKey(state), value); } catch (_) {}
        }
        function rememberChannel() {
            if (channel.disabled) return;
            channelDraft = channel.value;
            saveChannel(channelDraft);
            changeSelection();
        }
        function savedChannel() {
            try {
                var saved = localStorage.getItem(channelKey(state));
                if (saved === 'dev' || saved === 'stable') return saved;
            } catch (_) {}
            return null;
        }
        function preferredChannel() {
            var saved = savedChannel();
            if (saved) return saved;
            var sourceChanged = state.source_changed ?? ((state.candidate_url || '') !== (state.update_url || ''));
            return !sourceChanged && state.channel === 'dev' ? 'dev' : 'stable';
        }
        function candidateSelectionChanged() {
            return selectionChanged || hostChanged || !!state.source_changed || (!!state.channel && state.channel !== channel.value);
        }
        function changeSelection() {
            selectionChanged = true;
            if (statusKnown) drawResult();
            sync();
        }
        function sourceHost(url) {
            if (!url) return 'github.com';
            try { return new URL(url).host; }
            catch (e) { return url; }
        }
        function hasHostDraft() {
            return (updateHost.value.trim() || 'github.com') !== sourceHost(state.update_url);
        }
        var info = E('div'), message = E('p', {class: 'cw-foot', role: 'status', 'aria-live': 'polite'});
        var downloadBar = E('progress', {'aria-label': '软件下载进度'});
        var downloadDetail = E('span');
        var downloadMeter = E('div', {class: 'cw-update-download', hidden: true}, [downloadBar, downloadDetail]);
        var line = function(k, v) { return E('div', {class: 'cw-row'}, [E('span', {class: 'cw-key'}, k), E('span', {class: 'cw-value'}, v || '—')]); };
        var verificationRows = [
            {name: 'cowplay', label: '核心 APK 验签', value: E('span')},
            {name: 'luci-app-cowplay', label: 'LuCI APK 验签', value: E('span')}
        ];
        var verification = E('div', {'data-cw-verification': '', hidden: true, 'aria-live': 'polite'},
            verificationRows.map(function(row) { return line(row.label, row.value); }));
        var tagRow = line('版本标签', tag);
        var saveHost = E('button', {type: 'button', class: 'btn cbi-button cbi-button-neutral cw-btn', click: async function() {
            if (saveHost.disabled || canStart && !canStart() || !L.hasViewPermission()) return;
            busy = true;
            ++epoch;
            sync();
            try {
                state = await cp.call('update_set_url', updateHost.value.trim());
                hostChanged = false;
                if (channelDraft && !savedChannel()) saveChannel(channelDraft);
                channelDraft = null;
                selectionChanged = false;
                statusKnown = true;
                checkError = null;
                tag.value = '';
                draw();
                message.textContent = '更新主机已保存，请重新检查版本。';
            } catch (e) {
                message.textContent = '保存更新主机失败：' + e.message;
            } finally {
                busy = false;
                sync();
            }
        }}, '保存更新主机');
        var check = E('button', {type: 'button', class: 'btn cbi-button cbi-button-neutral cw-btn', click: async function() {
            if (check.disabled || canStart && !canStart() || !L.hasViewPermission()) return;
            var requestedUrl = state.update_url || '';
            var requestedTag = requestedUrl ? '' : tag.value.trim();
            var requestedChannel = channel.value;
            checkError = null;
            checking = true;
            drawResult();
            sync();
            try {
                ++epoch;
                var installed = state.installed_error ? null : state.installed;
                var result = await cp.call('update_check', requestedTag, requestedChannel);
                state = Object.assign({}, result, {installed: installed});
                statusKnown = true;
                channelDraft = null;
                selectionChanged = false;
            } catch (e) {
                statusKnown = false;
                checkError = {previousId: state.id, url: requestedUrl, tag: requestedTag, channel: requestedChannel, message: e.message};
            } finally {
                checking = false;
                draw();
                if (checkError || state.phase === 'checking' && shouldFollow()) refresh();
            }
        }}, '检查 GitHub 版本');
        var apply = E('button', {type: 'button', class: 'btn cbi-button cbi-button-negative cw-btn', click: async function() {
            if (apply.disabled || canStart && !canStart() || !L.hasViewPermission()) return;
            var id = state.id, version = state.version, selectedChannel = state.channel || 'stable';
            var savedUrl = state.update_url || '', candidateUrl = state.candidate_url || '', page = actionUI();
            var submitted = false;
            busy = true; sync();
            try {
                var current = function() {
                    return statusKnown && !state.locked && !state.installed_error && !state.configuration_error &&
                        !selectionChanged && !hostChanged && (state.update_url || '') === savedUrl &&
                        (state.candidate_url || '') === candidateUrl && channel.value === selectedChannel &&
                        (state.channel || 'stable') === selectedChannel && state.id === id &&
                        state.version === version && state.phase === 'ready' && L.hasViewPermission() &&
                        (!canStart || canStart()) && root.isConnected && actionUI() === page && (!isCurrent || isCurrent());
                };
                var first = !(state.installed || {}).cowplay;
                var from = '下载来源为 ' + (candidateUrl ? sourceHost(candidateUrl) : 'GitHub Releases') + '。';
                if (!await confirmation.ask({key: 'cowplay-update', title: '安装 ' + version + '？', description: (selectedChannel === 'dev' ? '所选为开发预发布，功能与稳定性尚在验证。' : '所选为正式版。') + from + '将下载并验证核心与 LuCI 两个软件包，通过后停止 CowPlay 并在设备本地备份配置和私有状态。画面和声音会中断，配置与配对保留。' + (first ? '首次核心安装会开启下次开机自启，当前不启动。' : '完成后恢复原运行和自启状态。') + '安装失败时不会自动降级或还原状态，请保留 LuCI 管理入口。', confirm: '确认安装', current: current}) || !current()) return;
                ++epoch;
                var fresh = await cp.call('update_status');
                if (!showStatus(fresh, current) || !current()) return;
                submitted = true;
                state = await cp.call('update_apply', id); draw();
            } catch (e) {
                if (!submitted && actionUI() !== page) return;
                statusKnown = false;
                drawResult();
                message.textContent = '安装请求未确认：' + e.message;
            }
            finally { busy = false; sync(); }
        }}, '安装所选版本');
        var acknowledge = E('button', {type: 'button', class: 'btn cbi-button cbi-button-neutral cw-btn', click: async function() {
            if (!statusKnown || busy || !L.hasViewPermission()) return;
            var id = state.id; busy = true; sync();
            try {
                var current = function() { return statusKnown && state.id === id && ['failed', 'interrupted'].indexOf(state.phase) >= 0 && L.hasViewPermission() && root.isConnected && (!isCurrent || isCurrent()); };
                if (!await confirmation.ask({key: 'cowplay-update-recovery', title: '确认已检查设备状态？', description: '请先在 LuCI 软件包和启动项中核对核心与 LuCI 的安装版本、服务和备份。本操作只解除更新任务锁定，保留备份，不修复软件包、不还原配置，也不启动服务。', confirm: '已检查，解除锁定', current: current}) || !current()) return;
                ++epoch; state = await cp.call('update_acknowledge', id); draw();
            } catch (e) { message.textContent = '解除锁定失败：' + e.message; }
            finally { busy = false; sync(); }
        }}, '检查恢复后解除锁定');
        function activeUpdate(phase) {
            return ['checking', 'queued', 'downloading', 'verifying', 'stopping', 'backing_up', 'installing', 'starting'].indexOf(phase) >= 0;
        }
        function failedCheck() {
            return state.phase === 'failed' && !state.version;
        }
        function runningRevision() {
            var match = /^cowplay-(\d+\.\d+\.\d+-r\d+)(?:-|$)/.exec(runningBuild && runningBuild() || '');
            return match && match[1];
        }
        function shouldFollow() {
            return !busy && !checking && root.isConnected && !document.hidden && (!isCurrent || isCurrent());
        }
        function followUpdate() {
            clearTimeout(followTimer);
            if (!shouldFollow()) return;
            var active = activeUpdate(state.phase);
            var finishing = state.locked && (failedCheck() || ['ready', 'current', 'unavailable', 'complete', 'superseded'].indexOf(state.phase) >= 0);
            var delay = active && state.phase !== 'checking' ? 1000 : (active || finishing ? 500 : 5000);
            followTimer = setTimeout(function() {
                if (shouldFollow()) refresh().catch(cp.failure);
            }, delay);
        }
        function sync() {
            var active = activeUpdate(state.phase);
            if (onBusy) onBusy(!statusKnown || checking || active || !!state.locked);
            var blocked = !statusKnown || !!(canStart && !canStart()) || busy || checking || active || !!state.locked || !!state.configuration_error || !L.hasViewPermission();
            updateHost.disabled = blocked;
            saveHost.disabled = blocked || !hostChanged;
            check.disabled = blocked || hostChanged;
            tagRow.hidden = !!state.update_url;
            tag.disabled = check.disabled || !!state.update_url;
            channel.disabled = check.disabled;
            apply.hidden = !statusKnown || checking || !!checkError || !!state.installed_error ||
                state.phase !== 'ready' || candidateSelectionChanged();
            apply.disabled = blocked || apply.hidden;
            acknowledge.hidden = !state.locked || failedCheck() || ['failed', 'interrupted'].indexOf(state.phase) < 0; acknowledge.disabled = !statusKnown || busy || checking || !L.hasViewPermission();
            check.textContent = checking || state.phase === 'checking' ? '正在检查…' : state.update_url ? '检查更新' : '检查 GitHub 版本';
            followUpdate();
        }
        function localSize(bytes) {
            if (bytes < 1024) return bytes + ' B';
            if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + ' KiB';
            return (bytes / (1024 * 1024)).toFixed(1) + ' MiB';
        }
        function drawDownload() {
            var progress = state.download_progress;
            downloadMeter.hidden = !statusKnown || state.phase !== 'downloading' || !progress ||
                !Number.isFinite(progress.received) || !Number.isFinite(progress.total) ||
                progress.total <= 0 || progress.received < 0 || progress.received > progress.total;
            if (downloadMeter.hidden) return;
            downloadBar.max = progress.total;
            downloadBar.value = progress.received;
            downloadDetail.textContent = localSize(progress.received) + ' / ' + localSize(progress.total) +
                '（' + Math.floor(100 * progress.received / progress.total) + '%）';
        }
        function drawVerification() {
            var results = state.package_verification || {};
            var pending = ['queued', 'downloading', 'verifying'].indexOf(state.phase) >= 0;
            var recorded = verificationRows.some(function(row) { return !!results[row.name]; });
            verification.hidden = !statusKnown || checking || state.phase === 'superseded' || !(pending || recorded);
            if (verification.hidden) return;
            var labels = {
                pending: pending ? '等待验签' : '未验签',
                verifying: state.phase === 'verifying' ? '正在验签' : '验签中断',
                passed: '已通过',
                failed: '未通过'
            };
            verificationRows.forEach(function(row) {
                var label = labels[results[row.name]] || labels.pending;
                if (row.value.textContent !== label) row.value.textContent = label;
            });
        }
        function drawResult() {
            var active = activeUpdate(state.phase);
            var installed = statusKnown && !state.installed_error ? state.installed : null;
            var versions = '—';
            if (installed) {
                versions = (installed.cowplay || '未安装') + ' / ' + (installed['luci-app-cowplay'] || '未安装');
            } else if (statusKnown && state.phase === 'installing') {
                versions = '安装中，完成后核对';
            }
            var running = runningRevision();
            var verifyingRuntime = runtimeRead && runtimeRead.page === actionUI() &&
                installed && runtimeRead.version === installed.cowplay;
            if (!active && !verifyingRuntime && installed && installed.cowplay && running && String(installed.cowplay).replace(/^v/, '') !== running) {
                versions = [versions, E('div', {class: 'cw-foot cw-error'}, '正在运行 ' + running + '；重启 CowPlay 后才会使用已安装版本。')];
            }
            var checkingVersion = checking || state.phase === 'checking';
            var selectionPending = candidateSelectionChanged();
            var changed = selectionPending || state.phase === 'superseded';
            var hasResult = statusKnown && !checkingVersion && !changed && !checkError;
            var version = state.version ? (state.arch ? state.version + ' / ' + state.arch : state.version) : '—';
            var candidate = '—';
            var operationFailed = state.phase === 'failed' || state.phase === 'interrupted';
            var finished = state.phase === 'complete' || state.phase === 'acknowledged';
            var feedback = state.message || '选择正式版或开发版渠道，再检查版本。';
            if (checkingVersion) {
                candidate = '正在检查…';
                feedback = '正在检查发布版本和清单签名';
            } else if (statusKnown && active) {
                candidate = version;
            } else if (checkError) {
                candidate = '未能确认版本';
                feedback = '检查请求未确认：' + checkError.message;
            } else if (statusKnown && operationFailed) {
                candidate = state.version ? version : '未能确认版本';
                if (state.phase === 'failed') feedback = (failedCheck() ? '检查失败：' : '更新失败：') + feedback;
            } else if (statusKnown && finished) {
                candidate = changed ? '待重新检查' : version;
            } else if (changed) {
                candidate = '待重新检查';
                if (state.phase !== 'superseded' || !state.message || selectionPending) {
                    feedback = '更新主机或版本选择已变化，请重新检查。';
                }
            } else if (hasResult && state.version) {
                candidate = version;
                if (state.phase === 'ready') feedback = '发现可安装版本 ' + state.version + '，发布清单签名已验证。';
                if (state.phase === 'current') feedback = '核心与 LuCI 已是所选版本 ' + state.version + '，无需更新。';
            } else if (hasResult && state.phase === 'unavailable') {
                candidate = '所选渠道暂无可用版本';
            }
            var shownChannel = (active || operationFailed) && state.channel ? state.channel : channel.value;
            info.replaceChildren(line('发布仓库', state.repository), line('已安装核心 / LuCI', versions), line('候选渠道', shownChannel === 'dev' ? '开发版（Pre-release）' : '正式版'), line('所选版本 / 架构', candidate));
            if (hasResult && (state.phase === 'ready' || state.phase === 'current')) info.appendChild(line('候选下载来源', state.candidate_url ? sourceHost(state.candidate_url) : 'GitHub Releases'));
            if (state.backup) info.appendChild(line('设备本地备份', state.backup));
            var text = active || checkingVersion || checkError || operationFailed || finished ?
                feedback : state.configuration_error || state.installed_error || feedback;
            if (message.textContent !== text) message.textContent = text;
            drawDownload();
            drawVerification();
        }
        function draw() {
            if (!hostChanged) updateHost.value = sourceHost(state.update_url);
            hostChanged = hasHostDraft();
            if (!selectionChanged) {
                channel.value = activeUpdate(state.phase) && state.channel ? state.channel : preferredChannel();
            }
            drawResult();
            sync();
        }
        function recheckRuntime(version) {
            var read = {page: actionUI(), version: version};
            runtimeRead = read;
            refreshHost().catch(cp.failure).finally(function() {
                if (runtimeRead !== read) return;
                runtimeRead = null;
                if (statusKnown && actionUI() === read.page) drawResult();
            });
        }
        function showStatus(result, valid) {
            if (!valid()) return false;
            var newCore = (result.installed || {}).cowplay, oldCore = (state.installed || {}).cowplay;
            var justCompleted = result.phase === 'complete' && result.service_was_running &&
                (state.phase !== 'complete' || state.id !== result.id);
            if (!activeUpdate(result.phase) && newCore && (newCore !== oldCore || justCompleted) &&
                runningRevision() !== newCore && (!isCurrent || isCurrent())) {
                recheckRuntime(newCore);
            }
            if (channelKey(result) !== channelKey(state)) {
                checkError = null;
                channelDraft = null;
                selectionChanged = false;
                tag.value = '';
            }
            if (checkError && result.id && result.id !== checkError.previousId &&
                result.channel === checkError.channel && (result.update_url || '') === checkError.url &&
                (!checkError.tag || result.tag === checkError.tag)) {
                checkError = null;
                channelDraft = null;
                selectionChanged = false;
            }
            var serviceChanged = result.phase !== state.phase &&
                ['backing_up', 'starting', 'failed'].indexOf(result.phase) >= 0 && !!result.version;
            state = result; statusKnown = true; draw();
            if (serviceChanged && (!isCurrent || isCurrent())) refreshHost().catch(cp.failure);
            return true;
        }
        function refresh() {
            if (checking || busy) return Promise.resolve();
            var page = isCurrent && isCurrent() ? actionUI() : null;
            if (refreshPending && refreshPending.epoch === epoch && refreshPending.page === page) return refreshPending.promise;
            var read = epoch;
            var valid = function() {
                return read === epoch && refreshPending && refreshPending.promise === pending &&
                    (page === null || (!document.hidden && actionUI() === page));
            };
            var pending = cp.call('update_status').then(function(result) {
                return showStatus(result, valid);
            }).catch(function(e) {
                if (!valid()) return;
                statusKnown = false;
                drawResult();
                message.textContent = '无法读取更新状态：' + e.message + '。正在重试。';
                sync();
                acknowledge.disabled = true;
            }).finally(function() { if (refreshPending && refreshPending.promise === pending) refreshPending = null; });
            refreshPending = {epoch: read, page: page, promise: pending};
            return pending;
        }
        var root = E('div', {class: 'cw-card', 'data-cw-updater': ''}, [
            info, line('更新主机', E('div', {class: 'cw-actions'}, [updateHost, saveHost])),
            E('p', {class: 'cw-foot'}, '填写主机名、IP 或主机:端口。留空使用 GitHub。Cloudflare 和自建镜像的路径会自动补齐。'),
            line('更新渠道', channel), tagRow, E('div', {class: 'cw-actions'}, [check, apply, acknowledge]),
            message, downloadMeter, verification, E('p', {class: 'cw-foot'}, '正式版与开发版分开检查，安装前验证签名和兼容性。更新会短暂中断画面和声音，配置与配对保留。')
        ]);
        document.addEventListener('visibilitychange', function() {
            if (document.hidden) {
                clearTimeout(followTimer);
                if (refreshPending && refreshPending.page !== null) refreshPending = null;
            } else if (shouldFollow()) {
                refresh();
            }
        });
        this.refreshStatus = refresh;
        draw(); check.disabled = true; if (onBusy) onBusy(true); refresh();
        return root;
    }
});
