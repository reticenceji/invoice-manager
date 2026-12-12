import { api, relaunchApp } from '../api.js';
import { refreshBoot, state } from '../state.js';
import { confirmDialog, esc, fmtBytes, formToObject, openModal, toast } from '../ui.js';
import { getZoom, zoomIn, zoomOut, zoomReset } from '../zoom.js';

function baseName(file) {
  return String(file ?? '').split(/[\\/]/).pop();
}

export default async function render(container) {
  await refreshBoot();
  const boot = state.boot;
  const categories = boot.categories;
  const types = boot.credentialTypes;

  const typeRows = types
    .map(
      (type) => `
      <tr>
        <td>
          <strong>${esc(type.name)}</strong>
          ${type.builtin ? '<span class="badge outline">内置</span>' : ''}
        </td>
        <td class="small muted">
          ${type.requirementUsage} 个条目要求 · ${type.templateUsage} 个类别模板${
            type.attachmentUsage > 0 ? ` · ${type.attachmentUsage} 个附件` : ''
          }
        </td>
        <td class="row-actions">
          <button class="btn sm ghost" data-rename-type="${esc(type.id)}">重命名</button>
          <button
            class="btn sm ghost danger-text"
            data-delete-type="${esc(type.id)}"
            ${type.usage > 0 ? 'disabled title="仍被条目要求或类别模板引用，无法删除"' : ''}
          >删除</button>
        </td>
      </tr>`,
    )
    .join('');

  const categoryCards = categories
    .map((category) => {
      const used = new Set(category.requirements.map((req) => req.credentialTypeId));
      const available = types.filter((type) => !used.has(type.id));
      return `
        <div class="category-card">
          <div class="card-head" style="margin-bottom: 8px">
            <h3>${esc(category.name)}</h3>
            <div class="actions" style="gap: 8px; align-items: center">
              <span class="muted small">${category.itemCount} 个条目 · ${category.requirements.length} 项默认凭据</span>
              <button
                class="btn sm ghost danger-text"
                data-delete-category="${esc(category.id)}"
                title="删除整个类别"
              >删除类别</button>
            </div>
          </div>
          <div class="template-list">
            ${
              category.requirements.length === 0
                ? '<span class="muted small">暂无默认凭据</span>'
                : category.requirements
                    .map(
                      (req) => `
                      <div class="template-row">
                        <span class="grow">${esc(req.credentialName)}</span>
                        <button
                          class="btn sm ${req.required ? '' : 'ghost muted'}"
                          data-toggle-template="${esc(category.id)}"
                          data-type="${esc(req.credentialTypeId)}"
                          title="点击切换必需 / 可选"
                        >${req.required ? '必需' : '可选'}</button>
                        <button
                          class="btn sm ghost danger-text"
                          data-remove-template="${esc(category.id)}"
                          data-type="${esc(req.credentialTypeId)}"
                        >移除</button>
                      </div>`,
                    )
                    .join('')
            }
          </div>
          ${
            available.length > 0
              ? `<div class="template-row" style="margin-top: 10px">
                   <select data-add-select="${esc(category.id)}">
                     ${available
                       .map((type) => `<option value="${esc(type.id)}">${esc(type.name)}</option>`)
                       .join('')}
                   </select>
                   <button class="btn sm" data-add-template="${esc(category.id)}">添加</button>
                 </div>`
              : ''
          }
        </div>`;
    })
    .join('');

  const latestBackups = boot.backups.slice(0, 3);
  const lastBackup = boot.backups[0];
  const configuredDir = boot.configuredDataDir ?? 'data';
  const restartPending =
    Boolean(boot.configuredDataDir) &&
    Boolean(boot.activeDataDir) &&
    boot.configuredResolvedDataDir !== boot.activeDataDir;

  const reimburseCategoryRows = (boot.reimbursementCategories ?? [])
    .map(
      (rc) => `
      <tr>
        <td>
          <strong>${esc(rc.name)}</strong>
          ${rc.builtin ? '<span class="badge outline">内置</span>' : ''}
        </td>
        <td class="small muted">${rc.usage} 个条目</td>
        <td>
          <button
            class="btn sm ${rc.countMode === 'days' ? '' : 'ghost'}"
            data-toggle-rc-mode="${esc(rc.id)}"
            title="点击切换统计方式"
          >${rc.countMode === 'days' ? '按天数' : '按单据数量'}</button>
        </td>
        <td class="row-actions">
          <button class="btn sm ghost" data-rename-rc="${esc(rc.id)}">重命名</button>
          <button class="btn sm ghost danger-text" data-delete-rc="${esc(rc.id)}">删除</button>
        </td>
      </tr>`,
    )
    .join('');

  container.innerHTML = `
    <div class="page-head">
      <div>
        <h1>设置</h1>
        <p class="sub">凭据类型、类别默认凭据、全局餐标与数据文件</p>
      </div>
    </div>

    <div class="card">
      <div class="card-head">
        <h2>数据保存位置</h2>
        <span class="muted small">保存到 config.json，重启程序后生效</span>
      </div>
      ${
        boot.envDataDir
          ? `<div class="alert red"><div><strong>环境变量覆盖中：</strong>INVOICE_DATA_DIR =
               <code class="mono">${esc(boot.envDataDir)}</code>。前端保存的目录在重启后仍会被该环境变量覆盖，需要先移除它。</div></div>`
          : ''
      }
      ${
        restartPending
          ? `<div class="alert"><div><strong>已保存新目录：</strong>${esc(
              boot.configuredResolvedDataDir,
            )}，重启后生效；当前仍使用 ${esc(boot.dataFile)}。</div></div>`
          : ''
      }
      <div class="kv-list">
        <div class="kv"><span>当前数据文件</span><code class="mono">${esc(boot.dataFile)}</code></div>
        <div class="kv"><span>配置文件</span><code class="mono">${esc(boot.configFile)}</code></div>
        <div class="kv">
          <span>配置中的目录</span>
          <code class="mono">${esc(boot.configuredResolvedDataDir || boot.activeDataDir || '')}</code>
        </div>
      </div>
      <form id="dataDirForm" class="form-grid" style="margin-top: 14px">
        <div class="field span-2">
          <span id="dataDirLabel">新的数据目录（绝对路径，或相对配置文件所在目录的路径）</span>
          <div class="input-with-button">
            <input
              id="dataDirInput"
              name="dataDir"
              value="${esc(configuredDir)}"
              placeholder="例如 D:\\OneDrive\\发票报销，或 data"
              autocomplete="off"
              aria-labelledby="dataDirLabel"
              required
            />
            <button class="btn ghost" type="button" data-pick-dir title="打开系统目录选择对话框">浏览…</button>
          </div>
        </div>
        <label class="check span-2">
          <input type="checkbox" name="copyCurrent" checked />
          同时把当前数据复制到新目录（目标已有 invoice-manager.db 时不覆盖）
        </label>
        <div class="actions span-2">
          <button class="btn primary" type="submit">保存目录</button>
          <button class="btn ghost" type="button" data-default-dir>填入默认 data</button>
          <button class="btn ghost" type="button" data-open-config>打开配置目录</button>
          <button class="btn ghost" type="button" data-relaunch title="修改数据目录后需要重启才能生效">重启应用</button>
        </div>
      </form>
      <p class="muted small" style="margin: 12px 0 0">
        重启前当前运行目录不变。目录必须可写；复制使用 SQLite VACUUM 生成独立副本，不会影响当前数据。
      </p>
    </div>

    <div class="card">
      <div class="card-head">
        <h2>数据与备份</h2>
        <span class="muted small">全部数据（含发票图片）保存在单个 SQLite 文件中</span>
      </div>
      <div class="kv-list">
        <div class="kv"><span>数据文件</span><code class="mono">${esc(boot.dataFile)}</code></div>
        <div class="kv"><span>数据库大小</span><span>${fmtBytes(boot.dbSizeBytes)}</span></div>
        <div class="kv"><span>附件占用</span><span>${fmtBytes(boot.attachmentBytes)}</span></div>
        <div class="kv"><span>单个附件上限</span><span>${boot.maxUploadMB} MB</span></div>
        <div class="kv">
          <span>最近备份</span>
          <span>${
            lastBackup
              ? `${esc(lastBackup.name)} · ${fmtBytes(lastBackup.sizeBytes)} · ${esc(
                  new Date(lastBackup.mtime).toLocaleString('zh-CN'),
                )}`
              : '还没有备份'
          }</span>
        </div>
      </div>
      <div class="actions" style="margin-top: 14px">
        <button class="btn" data-open-dir>打开数据目录</button>
        <button class="btn primary" data-backup>立即备份</button>
        <a class="btn ghost" href="#/search">导出报销清单</a>
      </div>
      <p class="muted small" style="margin: 12px 0 0">
        建议：把 data 目录放到 OneDrive 等同步盘时，先退出程序再等待同步完成，避免云端拿到写入中的文件。
        备份保存在 data/backups，自动保留最近 10 份；数据文件本身复制出来即可恢复。
      </p>
      ${
        latestBackups.length > 1
          ? `<details class="small muted" style="margin-top: 10px">
               <summary>查看最近备份</summary>
               <ul class="about-list" style="margin-top: 6px">
                 ${latestBackups
                   .map(
                     (backup) =>
                       `<li>${esc(backup.name)} · ${fmtBytes(backup.sizeBytes)} · ${esc(
                         new Date(backup.mtime).toLocaleString('zh-CN'),
                       )}</li>`,
                   )
                   .join('')}
               </ul>
             </details>`
          : ''
      }
    </div>

    <div class="card">
      <div class="card-head">
        <h2>外观</h2>
        <span class="muted small">深色模式会同时应用到弹窗、表格、表单和提示</span>
      </div>
      <div class="pill-group" aria-label="外观模式">
        <button type="button" class="pill" data-theme-option="system">跟随系统</button>
        <button type="button" class="pill" data-theme-option="light">浅色</button>
        <button type="button" class="pill" data-theme-option="dark">深色</button>
      </div>
    </div>

    <div class="card">
      <div class="card-head">
        <h2>界面缩放</h2>
        <span class="muted small">快捷键 Ctrl + = / Ctrl + - / Ctrl + 0</span>
      </div>
      <div class="zoom-row">
        <button class="btn sm" data-zoom-out title="缩小（Ctrl + -）">缩小</button>
        <span class="zoom-value" data-zoom-value>${Math.round(getZoom() * 100)}%</span>
        <button class="btn sm" data-zoom-in title="放大（Ctrl + =）">放大</button>
        <button class="btn sm ghost" data-zoom-reset>重置为 100%</button>
        <span class="muted small">缩放会重新排版文字而不是把界面拉糊；比例会记住，下次启动沿用。</span>
      </div>
    </div>

    <div class="card">
      <div class="card-head">
        <h2>凭据类型</h2>
        <button class="btn sm primary" data-add-type>＋ 新增类型</button>
      </div>
      <div class="table-wrap">
        <table>
          <thead><tr><th>名称</th><th>使用情况</th><th></th></tr></thead>
          <tbody>${typeRows}</tbody>
        </table>
      </div>
      <p class="muted small" style="margin: 10px 0 0">
        凭据类型是“发票 / 行程单 / 付款记录”等材料名称；条目可以按需增删要求，类别模板只影响新建条目时的默认值。
      </p>
    </div>

    <div class="card">
      <div class="card-head">
        <h2>报销分类</h2>
        <button class="btn sm primary" data-add-rc>＋ 新增分类</button>
      </div>
      <div class="table-wrap">
        <table>
          <thead><tr><th>名称</th><th>使用情况</th><th>统计方式</th><th></th></tr></thead>
          <tbody>${reimburseCategoryRows}</tbody>
        </table>
      </div>
      <p class="muted small" style="margin: 10px 0 0">
        报销分类用于项目页的「报销汇总」表（单据数量 / 天数与申报金额）。新建条目时会按类别和名称自动归类，可在条目里手动修改；删除分类后相关条目会变为「未分类」。
      </p>
    </div>

    <div class="card">
      <div class="card-head">
        <h2>餐饮补助</h2>
        <span class="muted small">全局餐标，应用到所有项目</span>
      </div>
      <form id="mealForm" class="form-grid">
        <label class="field">
          <span>每天餐标（元/天）*</span>
          <input
            name="meal_rate"
            type="number"
            min="0"
            step="0.01"
            required
            value="${((boot.settings?.mealRateCents ?? 10000) / 100).toFixed(2)}"
          />
        </label>
        <div class="field span-2">
          <p class="muted small" style="margin: 0">
            项目餐补 = 餐标报销天数 × 每天餐标。天数默认按出差天数（含首尾）计算，可在新建/编辑项目时单独修改，填 0 表示不计餐补。
          </p>
        </div>
        <div class="actions span-2">
          <button class="btn primary" type="submit">保存餐标</button>
        </div>
      </form>
    </div>

    <div class="card">
      <div class="card-head">
        <h2>类别默认凭据</h2>
        <div class="actions" style="gap: 10px; align-items: center">
          <span class="muted small">新建条目选择类别时自动带出，可在条目内逐条调整</span>
          <button class="btn sm primary" data-add-category>＋ 新增类别</button>
        </div>
      </div>
      <div class="category-grid">${categoryCards}</div>
      <p class="muted small" style="margin: 12px 0 0">
        删除类别后，该类别的默认凭据会一并删除，已有条目会变为“未分类”（条目和附件不会丢失）。
      </p>
    </div>

    <div class="card">
      <div class="card-head"><h2>关于</h2><span class="muted small">v${esc(boot.version ?? '')}</span></div>
      <ul class="about-list">
        <li>数据为单个 SQLite 文件，附件以二进制内嵌，复制该文件即可备份/迁移。</li>
        <li>数据只在本机处理：应用不监听任何网络端口，前端与后端通过应用内部通道通信。</li>
        <li>修改数据位置：在「数据保存位置」中修改后重启应用；也可直接编辑 config.json，或设置环境变量 <code class="mono">INVOICE_DATA_DIR</code>。</li>
        <li>配置文件位置：便携运行时放在程序所在目录（该目录不可写时改用系统配置目录）；通过安装包安装时位于系统配置目录。</li>
        <li>退出：关闭窗口即可；每次操作后数据都已写入数据库文件。</li>
      </ul>
    </div>
  `;

  container.querySelectorAll('[data-open-dir]').forEach((button) => {
    button.addEventListener('click', async () => {
      try {
        await api.post('/api/open-data-dir');
        toast('已打开数据目录', 'success');
      } catch (err) {
        toast(err.message, 'error');
      }
    });
  });

  container.querySelectorAll('[data-backup]').forEach((button) => {
    button.addEventListener('click', async () => {
      button.disabled = true;
      try {
        const data = await api.post('/api/backup');
        toast(`已备份：${baseName(data.backup.file)}`, 'success');
        await render(container);
      } catch (err) {
        toast(err.message, 'error');
        button.disabled = false;
      }
    });
  });

  container.querySelector('[data-zoom-in]')?.addEventListener('click', () => zoomIn());
  container.querySelector('[data-zoom-out]')?.addEventListener('click', () => zoomOut());
  container.querySelector('[data-zoom-reset]')?.addEventListener('click', () => zoomReset());

  const dataDirForm = container.querySelector('#dataDirForm');
  dataDirForm?.addEventListener('submit', async (event) => {
    event.preventDefault();
    const values = formToObject(dataDirForm);
    const submitButton = dataDirForm.querySelector('[type="submit"]');
    submitButton.disabled = true;
    try {
      const result = await api.put('/api/settings/data-dir', {
        dataDir: values.dataDir,
        copyCurrent: values.copyCurrent,
      });
      let message = '已保存到配置文件';
      if (result.copied) message += '，当前数据已复制到新目录';
      else if (result.targetHasDatabase) message += '；目标目录已有数据文件，未覆盖';
      if (result.envDataDir) message += '；环境变量 INVOICE_DATA_DIR 仍会覆盖此设置';
      message += '，重启后生效';
      toast(message, 'success', 7000);
      await render(container);
    } catch (err) {
      toast(err.message, 'error', 7000);
    } finally {
      submitButton.disabled = false;
    }
  });

  container.querySelector('[data-default-dir]')?.addEventListener('click', () => {
    const input = dataDirForm?.elements.dataDir;
    if (!input) return;
    input.value = 'data';
    input.focus();
  });

  const mealForm = container.querySelector('#mealForm');
  mealForm?.addEventListener('submit', async (event) => {
    event.preventDefault();
    const values = formToObject(mealForm);
    const submitButton = mealForm.querySelector('[type="submit"]');
    submitButton.disabled = true;
    try {
      await api.put('/api/settings/meal', { meal_rate: values.meal_rate });
      toast('餐标已保存，项目餐补与报销汇总已按新标准更新', 'success');
      await render(container);
    } catch (err) {
      toast(err.message, 'error', 7000);
      submitButton.disabled = false;
    }
  });

  const pickDirButton = container.querySelector('[data-pick-dir]');
  pickDirButton?.addEventListener('click', async () => {
    const input = dataDirForm?.elements.dataDir;
    if (!input || pickDirButton.disabled) return;
    const label = pickDirButton.textContent;
    pickDirButton.disabled = true;
    pickDirButton.textContent = '选择中…';
    try {
      const result = await api.post('/api/pick-directory', { initialDir: input.value.trim() });
      if (result.path) {
        input.value = result.path;
        input.focus();
        toast('已选择目录，请点击「保存目录」生效', 'success');
      }
    } catch (err) {
      toast(err.message, 'error', 8000);
    } finally {
      pickDirButton.disabled = false;
      pickDirButton.textContent = label;
    }
  });

  container.querySelector('[data-open-config]')?.addEventListener('click', async () => {
    try {
      await api.post('/api/open-config-dir');
      toast('已打开配置目录', 'success');
    } catch (err) {
      toast(err.message, 'error');
    }
  });

  container.querySelector('[data-relaunch]')?.addEventListener('click', async () => {
    const confirmed = await confirmDialog({
      title: '重启应用',
      message: '确定现在重启吗？尚未保存的输入会丢失。',
      okText: '立即重启',
      danger: false,
    });
    if (!confirmed) return;
    try {
      await relaunchApp();
    } catch (err) {
      toast(err.message, 'error');
    }
  });

  container.querySelectorAll('[data-add-type]').forEach((button) => {
    button.addEventListener('click', () => {
      openModal({
        title: '新增凭据类型',
        body: `<form><label class="field"><span>名称 *</span><input name="name" maxlength="60" required placeholder="例如：电子签收单" /></label></form>`,
        onOk: async (form) => {
          const name = formToObject(form).name;
          if (!name) {
            toast('请输入名称', 'error');
            return false;
          }
          await api.post('/api/credential-types', { name });
          toast('凭据类型已新增', 'success');
          await render(container);
        },
      });
    });
  });

  container.querySelectorAll('[data-rename-type]').forEach((button) => {
    button.addEventListener('click', () => {
      const type = types.find((entry) => entry.id === button.dataset.renameType);
      if (!type) return;
      openModal({
        title: '重命名凭据类型',
        body: `<form><label class="field"><span>名称 *</span><input name="name" maxlength="60" required value="${esc(
          type.name,
        )}" /></label></form>`,
        onOk: async (form) => {
          const name = formToObject(form).name;
          if (!name) {
            toast('请输入名称', 'error');
            return false;
          }
          await api.patch(`/api/credential-types/${encodeURIComponent(type.id)}`, { name });
          toast('已重命名', 'success');
          await render(container);
        },
      });
    });
  });

  container.querySelectorAll('[data-delete-type]').forEach((button) => {
    button.addEventListener('click', async () => {
      const type = types.find((entry) => entry.id === button.dataset.deleteType);
      if (!type) return;
      const confirmed = await confirmDialog({
        title: '删除凭据类型',
        message: `确定删除凭据类型「${type.name}」吗？`,
        okText: '删除',
      });
      if (!confirmed) return;
      try {
        await api.del(`/api/credential-types/${encodeURIComponent(type.id)}`);
        toast('凭据类型已删除', 'success');
        await render(container);
      } catch (err) {
        toast(err.message, 'error');
      }
    });
  });

  const reimburseCategories = () => state.boot?.reimbursementCategories ?? [];

  container.querySelectorAll('[data-add-rc]').forEach((button) => {
    button.addEventListener('click', () => {
      openModal({
        title: '新增报销分类',
        body: `
          <form>
            <label class="field">
              <span>名称 *</span>
              <input name="name" maxlength="60" required placeholder="例如：会议费" />
            </label>
            <label class="field" style="margin-top: 12px">
              <span>统计方式</span>
              <select name="count_mode">
                <option value="count">按单据数量</option>
                <option value="days">按天数</option>
              </select>
            </label>
          </form>`,
        onOk: async (form) => {
          const values = formToObject(form);
          if (!values.name) {
            toast('请输入名称', 'error');
            return false;
          }
          await api.post('/api/reimburse-categories', { name: values.name, count_mode: values.count_mode });
          toast('报销分类已新增', 'success');
          await render(container);
        },
      });
    });
  });

  container.querySelectorAll('[data-rename-rc]').forEach((button) => {
    button.addEventListener('click', () => {
      const rc = reimburseCategories().find((entry) => entry.id === button.dataset.renameRc);
      if (!rc) return;
      openModal({
        title: '重命名报销分类',
        body: `<form><label class="field"><span>名称 *</span><input name="name" maxlength="60" required value="${esc(
          rc.name,
        )}" /></label></form>`,
        onOk: async (form) => {
          const name = formToObject(form).name;
          if (!name) {
            toast('请输入名称', 'error');
            return false;
          }
          await api.patch(`/api/reimburse-categories/${encodeURIComponent(rc.id)}`, { name });
          toast('已重命名', 'success');
          await render(container);
        },
      });
    });
  });

  container.querySelectorAll('[data-toggle-rc-mode]').forEach((button) => {
    button.addEventListener('click', async () => {
      const rc = reimburseCategories().find((entry) => entry.id === button.dataset.toggleRcMode);
      if (!rc) return;
      try {
        await api.patch(`/api/reimburse-categories/${encodeURIComponent(rc.id)}`, {
          count_mode: rc.countMode === 'days' ? 'count' : 'days',
        });
        toast(`「${rc.name}」已改为${rc.countMode === 'days' ? '按单据数量' : '按天数'}统计`, 'success');
        await render(container);
      } catch (err) {
        toast(err.message, 'error');
      }
    });
  });

  container.querySelectorAll('[data-delete-rc]').forEach((button) => {
    button.addEventListener('click', async () => {
      const rc = reimburseCategories().find((entry) => entry.id === button.dataset.deleteRc);
      if (!rc) return;
      const itemsNote =
        rc.usage > 0
          ? `有 ${rc.usage} 个条目正在使用该分类，删除后会变为“未分类”（条目和附件保留）。`
          : '没有条目使用该分类。';
      const confirmed = await confirmDialog({
        title: '删除报销分类',
        message: `确定删除「${rc.name}」吗？\n${itemsNote}`,
        okText: '删除分类',
      });
      if (!confirmed) return;
      try {
        await api.del(`/api/reimburse-categories/${encodeURIComponent(rc.id)}`);
        toast('报销分类已删除', 'success');
        await render(container);
      } catch (err) {
        toast(err.message, 'error');
      }
    });
  });

  container.querySelectorAll('[data-add-category]').forEach((button) => {
    button.addEventListener('click', () => {
      openModal({
        title: '新增类别',
        body: `<form><label class="field"><span>类别名称 *</span><input name="name" maxlength="60" required placeholder="例如：加油费" /></label></form>`,
        onOk: async (form) => {
          const name = formToObject(form).name;
          if (!name) {
            toast('请输入类别名称', 'error');
            return false;
          }
          await api.post('/api/categories', { name });
          toast('类别已新增，可在类别卡片里添加默认凭据', 'success');
          await render(container);
        },
      });
    });
  });

  container.querySelectorAll('[data-delete-category]').forEach((button) => {
    button.addEventListener('click', async () => {
      const category = categories.find((entry) => entry.id === button.dataset.deleteCategory);
      if (!category) return;
      const itemsNote =
        category.itemCount > 0
          ? `该类别下有 ${category.itemCount} 个条目，删除后会变为“未分类”（条目和附件保留）。`
          : '该类别下没有条目。';
      const confirmed = await confirmDialog({
        title: '删除类别',
        message: `确定删除类别「${category.name}」吗？\n${itemsNote}\n它的 ${category.requirements.length} 条默认凭据也会一并删除，且无法恢复。`,
        okText: '删除类别',
      });
      if (!confirmed) return;
      try {
        const data = await api.del(`/api/categories/${encodeURIComponent(category.id)}`);
        toast(
          data.affectedItems > 0
            ? `类别已删除，${data.affectedItems} 个条目已变为未分类`
            : '类别已删除',
          'success',
        );
        await render(container);
      } catch (err) {
        toast(err.message, 'error');
      }
    });
  });

  async function saveTemplate(categoryId, requirements) {
    try {
      await api.put(`/api/categories/${encodeURIComponent(categoryId)}/requirements`, {
        requirements: requirements.map((req) => ({
          credential_type_id: req.credentialTypeId,
          required: req.required,
        })),
      });
      toast('凭据模板已更新', 'success');
      await render(container);
    } catch (err) {
      toast(err.message, 'error');
    }
  }

  container.querySelectorAll('[data-toggle-template]').forEach((button) => {
    button.addEventListener('click', () => {
      const category = categories.find((entry) => entry.id === button.dataset.toggleTemplate);
      if (!category) return;
      const requirements = category.requirements.map((req) => ({
        credentialTypeId: req.credentialTypeId,
        required: req.credentialTypeId === button.dataset.type ? !req.required : req.required,
      }));
      saveTemplate(category.id, requirements);
    });
  });

  container.querySelectorAll('[data-remove-template]').forEach((button) => {
    button.addEventListener('click', () => {
      const category = categories.find((entry) => entry.id === button.dataset.removeTemplate);
      if (!category) return;
      const requirements = category.requirements
        .filter((req) => req.credentialTypeId !== button.dataset.type)
        .map((req) => ({ credentialTypeId: req.credentialTypeId, required: req.required }));
      saveTemplate(category.id, requirements);
    });
  });

  container.querySelectorAll('[data-add-template]').forEach((button) => {
    button.addEventListener('click', () => {
      const category = categories.find((entry) => entry.id === button.dataset.addTemplate);
      if (!category) return;
      const select = container.querySelector(`[data-add-select="${CSS.escape(category.id)}"]`);
      const typeId = select?.value;
      if (!typeId) return;
      const requirements = [
        ...category.requirements.map((req) => ({
          credentialTypeId: req.credentialTypeId,
          required: req.required,
        })),
        { credentialTypeId: typeId, required: true },
      ];
      saveTemplate(category.id, requirements);
    });
  });
}
