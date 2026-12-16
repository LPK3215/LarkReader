<script setup lang="ts">
// ============================================================================
// TerminalView —— 飞书终端管理页
//
// 运行期维护面板：手动体检环境（Node / lark-cli / 应用配置 / 登录状态）、
// 手动登录飞书（设备码流）、退出登录 / 切换账号。
// 与右上角状态胶囊共用 stores/auth.ts，状态实时一致；动作全部走 IPC
// （api/env.ts），不保留浏览器假数据。
//
// 登录模型与 onboarding 一致：start_login 拿设备码 -> 展示二维码/链接待用户授权 ->
// complete_login 单次阻塞等待授权完成（勿并发轮询）。不自动拉起浏览器。
// ============================================================================

import { computed, onMounted, ref } from "vue";
import type { EnvStatus, ScopeCheck } from "../api/types";
import { useAuthStore } from "../stores/auth";
import AppIcon from "../components/AppIcon.vue";
import AppConfigGuide from "../components/AppConfigGuide.vue";
import { dialog, message } from "../composables/useMessage";

const auth = useAuthStore();
const showAppGuide = ref(false);

type RowState = "ok" | "warn" | "error";

interface Row {
  key: string;
  label: string;
  detail: string;
  state: RowState;
  /** 当行右侧出现修复按钮的文案（cli -> 安装/更新，app 未配置 -> 去创建） */
  action?: string;
}

const ICON: Record<RowState, string> = {
  ok: "check-circle",
  warn: "alert-circle",
  error: "close-circle",
};

/** 把 env 翻译成环境卡里的逐项状态（与 onboarding 页面同口径）。 */
function buildRows(env: EnvStatus): Row[] {
  const out: Row[] = [];

  out.push({
    key: "node",
    label: "Node.js",
    detail: env.node_installed ? `v${env.node_version ?? "未知"}` : "未检测到 Node.js",
    state: env.node_installed ? "ok" : "error",
  });

  out.push({
    key: "cli",
    label: "lark-cli",
    detail: env.lark_cli_installed
      ? env.lark_cli_compatible
        ? env.lark_cli_version ?? "已安装"
        : `${env.lark_cli_version ?? ""}（版本不兼容）`
      : "未安装",
    state: env.lark_cli_compatible ? "ok" : env.lark_cli_installed ? "warn" : "error",
    action: env.lark_cli_compatible ? undefined : "安装/更新",
  });

  out.push({
    key: "app",
    label: "飞书应用配置",
    detail: env.app_configured ? env.app_id ?? "已配置" : "未配置",
    state: env.app_configured ? "ok" : "error",
    action: env.app_configured ? undefined : "去创建",
  });

  const needRefresh = env.logged_in && env.token_status === "needs_refresh";
  out.push({
    key: "login",
    label: "飞书登录状态",
    detail: env.logged_in
      ? `已登录 · ${env.user_name ?? "已授权"}${needRefresh ? "（待刷新）" : ""}`
      : "未登录",
    state: env.logged_in ? (needRefresh ? "warn" : "ok") : "warn",
  });

  // 授权范围：把"导出时才会撞上的缺权限"提前到体检里暴露。
  // 只有确认缺项（missing）才给修复按钮并拦截导出；unknown 只提示不阻断。
  const scope = env.scope_check;
  const scopeState = scope?.state ?? "";
  out.push({
    key: "scope",
    label: "授权范围",
    detail: describeScope(scope),
    state: scopeState === "ok" ? "ok" : scopeState === "missing" ? "error" : "warn",
    action: scopeState === "missing" || scopeState === "limited" ? "清除并重新登录" : undefined,
  });

  return out;
}

/** 授权范围行的明细文案（口径与账号卡一致，避免两处说法漂移）。 */
function describeScope(scope?: ScopeCheck): string {
  if (!scope) return "尚未检测";
  switch (scope.state) {
    case "ok":
      return scope.granted.length > 0
        ? `已授权 ${scope.granted.length} 项 · 申请的 ${scope.required.length} 项齐全`
        : scope.message || "必需权限齐全";
    case "limited":
      return "尚未授权查询音视频下载权限，可继续下载";
    case "missing":
      return `缺少 ${scope.missing.length} 项：${scope.missing.join("、")}`;
    case "skipped":
      return scope.message || "未登录，暂未检查";
    default:
      return scope.message || "无法确认授权范围";
  }
}

const rows = computed<Row[]>(() => (auth.env ? buildRows(auth.env) : []));

/** check_errors 里版本兼容性已并入 cli 行，这里只展示其余体检异常。 */
const extraErrors = computed(
  () => (auth.env?.check_errors ?? []).filter((e) => e.component !== "lark_cli_version")
);

const tokenLabel = computed(() => {
  const t = auth.tokenStatus;
  return t === "ready" ? "凭据有效" : t === "needs_refresh" ? "凭据待刷新" : "无凭据";
});

/**
 * 登录刚完成、env 还在刷新同步时（loggedIn 尚未翻转），先把账号卡显示出来，
 * 避免成功瞬间闪回「开始登录」又跳成已登录。
 */
const accountShown = computed(() => auth.loggedIn || auth.loginState === "done");
const accountSub = computed(() =>
  auth.loggedIn ? tokenLabel.value : "登录已确认，同步状态中…"
);

/**
 * 账号卡下方的凭据/授权说明。
 * 授权范围缺项时直接把"缺什么"写在卡片上——这是用户最需要看到、也最容易错过的一句。
 */
const accountTip = computed(() => {
  const scope = auth.env?.scope_check;
  if (!scope || scope.state === "skipped") {
    return "凭据由 lark-cli 本地保管；退出后再次导出文档前需要重新授权。";
  }
  if (scope.state === "missing" || scope.state === "limited") {
    return scope.message;
  }
  if (scope.state === "unknown") {
    return `凭据由 lark-cli 本地保管；授权范围未能确认（${scope.message}）。`;
  }
  return `凭据由 lark-cli 本地保管；${scope.message}。`;
});

/** 进入页面立即体检一次，保证看到的是最新状态。 */
onMounted(() => {
  void auth.refresh();
});

async function onRefresh() {
  await auth.refresh();
}

// ---- lark-cli 安装方式：自动（带进度）/ 手动（复制命令去终端） ----
// 命令与后端 SUPPORTED_LARK_CLI_VERSION 保持一致
const INSTALL_CMD = "npm install -g @larksuite/cli@1.0.93";

/** null=收起 choose=二选一 auto=自动安装进行中 */
const cliPanel = ref<null | "choose" | "auto">(null);

function askInstallCli() {
  cliPanel.value = "choose";
}

async function autoInstallCli() {
  cliPanel.value = "auto";
  await auth.installCli();
  if (!auth.envError) message.success("lark-cli 已就绪");
  cliPanel.value = null;
}

async function manualInstallCli() {
  try {
    await navigator.clipboard.writeText(INSTALL_CMD);
    message.success("安装命令已复制，去终端运行后点「重新检测」");
  } catch {
    message.warning(`复制失败，请手动输入：${INSTALL_CMD}`);
  }
  cliPanel.value = null;
}

async function onBeginLogin() {
  await auth.beginLogin();
}

function cancelLogin() {
  auth.cancelLogin();
}

/** 显式在系统浏览器打开授权链接（不再自动弹；扫码那条路始终可用） */
async function openVerificationUrl() {
  await auth.openVerification();
}

/** 登录环节复制设备码 / 授权链接：自动打开失败时用户可自行处理 */
async function copyLoginValue(kind: "code" | "url") {
  const text = kind === "code" ? auth.deviceCode : auth.verificationUrl;
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    message.success(kind === "code" ? "设备码已复制" : "链接已复制");
  } catch {
    message.warning("复制失败，请手动选择复制");
  }
}

/** 环境卡里各行的修复按钮：一行一个动作，避免把动作塞进 key 判断的表达式里 */
function onRowAction(row: Row) {
  if (row.key === "app") {
    showAppGuide.value = true;
  } else if (row.key === "scope") {
    confirmResetLogin();
  } else {
    askInstallCli();
  }
}

/**
 * 清除登录态并重新登录 —— 授权范围缺项的唯一修复路径。
 *
 * 必须先 logout：lark-cli 只保留一个令牌槽位，旧令牌里没有新增的 scope，
 * 不先删除就等于继续用旧令牌。应用后台未开通对应权限点时，光重新登录也不够，
 * 所以文案里同时点出这一步。
 */
function confirmResetLogin() {
  const missing = auth.scopeMissing.length
    ? auth.scopeMissing.join("、")
    : "未知权限项";
  dialog.warning({
    title: "清除登录态并重新登录",
    content:
      `当前授权缺少：${missing}。将先删除本机（lark-cli）保存的飞书令牌，` +
      "再发起一次浏览器授权，新令牌才会带上最新的权限范围。" +
      "若飞书开放平台里该应用尚未开通这些权限点，需先在应用「权限管理」中开启，重新登录才有效。",
    positiveText: "清除并重新登录",
    onPositiveClick: async () => {
      try {
        await auth.resetLogin();
        message.success("已清除旧登录态，请在新打开的授权页完成授权");
      } catch (err) {
        message.error(String(err));
      }
    },
  });
}

function onLogout() {
  dialog.warning({
    title: "退出飞书登录",
    content: `确定退出账号「${auth.userName ?? ""}」吗？退出会删除本机保存的飞书登录令牌，之后需重新在浏览器授权才能继续导出文档；已导出的本地文件不受影响。`,
    positiveText: "退出登录",
    onPositiveClick: async () => {
      try {
        await auth.logout();
        message.success("已退出飞书登录");
      } catch (err) {
        message.error(String(err));
      }
    },
  });
}

function onSwitchAccount() {
  dialog.warning({
    title: "切换飞书账号",
    content: "将先退出当前登录，再发起新的飞书授权。确定继续吗？",
    positiveText: "退出并登录新账号",
    onPositiveClick: async () => {
      try {
        await auth.logout();
        await auth.beginLogin();
      } catch (err) {
        message.error(String(err));
      }
    },
  });
}

/**
 * 彻底清除本机授权与登录信息 —— 比「退出登录」更狠的一档，只在异常时用。
 *
 * 什么时候用：退出重登后授权页仍提示「当前账号（豆包账号）无法使用 xx 的飞书 CLI」，
 * 或环境卡里「飞书应用配置」怎么都配不对时。根因是隔离浏览器的 profile 里留着旧账号的
 * 登录态、lark-cli 里留着旧应用绑定——光退出登录清不掉这两处，所以只能整体清零重来。
 */
function onPurgeAll() {
  dialog.warning({
    title: "清除所有授权与信息",
    content:
      "将删除本机保存的全部授权与登录信息：lark-cli 的飞书令牌、飞书应用绑定、" +
      "登录过程缓存与刷新锁，以及隔离浏览器的整个 profile" +
      "（豆包 / 飞书的登录态都在里面，这也是「换了账号仍显示旧账号」的原因）。" +
      "清完后需要重新创建飞书应用并登录。导出设置（导出目录、并发数）与历史记录会保留，" +
      "已导出的本地文件不受影响。确定继续吗？",
    positiveText: "全部清除",
    onPositiveClick: async () => {
      try {
        const note = await auth.purgeAll();
        message.success(note || "已清除本机全部授权与登录信息");
      } catch (err) {
        message.error(String(err));
      }
    },
  });
}
</script>

<template>
  <div class="lr-page">
    <header class="lr-page__head">
      <h1 class="lr-page__title">飞书终端</h1>
      <p class="lr-page__desc">
        检查运行环境与飞书连接状态；登录、退出或切换账号都在这里手动完成
      </p>
    </header>

    <div class="lr-page__body lr-term">
      <!-- 账号卡 -->
      <section class="lr-card">
        <header class="lr-card__head">
          <span class="lr-card__title">飞书账号</span>
          <span class="lr-card__meta">{{ accountShown ? "已登录" : "未登录" }}</span>
        </header>
        <div class="lr-card__body">
          <!-- 已登录（或刚授权完成、env 正在同步） -->
          <template v-if="accountShown">
            <div class="lr-term__account">
              <span class="lr-term__avatar">
                <AppIcon name="user" :size="16" />
              </span>
              <span class="lr-term__accountmain">
                <span class="lr-term__accountname lr-selectable">
                  {{ auth.userName || "已授权账号" }}
                </span>
                <span class="lr-term__accountsub">{{ accountSub }}</span>
              </span>
            </div>
            <p class="lr-term__tip" :class="{ 'is-warn': auth.scopesIncomplete || auth.mediaScopeLimited }">
              {{ accountTip }}
            </p>
            <div class="lr-term__actions">
              <button
                v-if="auth.scopesIncomplete || auth.mediaScopeLimited"
                class="lr-btn lr-btn--primary"
                @click="confirmResetLogin"
              >
                清除登录态并重新登录
              </button>
              <button class="lr-btn lr-btn--secondary" @click="onSwitchAccount">
                切换账号
              </button>
              <button
                class="lr-btn lr-btn--danger"
                :disabled="auth.loggingOut"
                @click="onLogout"
              >
                {{ auth.loggingOut ? "退出中…" : "退出登录" }}
              </button>
            </div>
          </template>

          <!-- 等待授权 -->
          <div v-else-if="auth.loginState === 'awaiting'" class="lr-term__device">
            <p class="lr-term__devlabel">
              {{ auth.browserNote || "正在打开隔离浏览器（干净独立窗口），请稍候…" }}
            </p>
            <div v-if="auth.qrMarkup" class="lr-term__qr" v-html="auth.qrMarkup"></div>
            <p class="lr-term__qrnote">
              在刚打开的浏览器窗口里：① 若显示登录页，先用手机（豆包 / 飞书）扫码登录；
              ② 再点「开通并授权」，有「一并开通并授权…免审权限修改」的勾选框就一并勾上。
              不方便用电脑时，直接手机扫上面的二维码。
            </p>
            <code class="lr-term__url lr-selectable">{{ auth.verificationUrl }}</code>
            <div class="lr-term__devops">
              <button class="lr-btn lr-btn--primary" @click="openVerificationUrl">
                <AppIcon name="external" :size="14" />
                重新打开授权页
              </button>
              <button class="lr-btn lr-btn--secondary" @click="copyLoginValue('url')">
                复制链接
              </button>
              <button class="lr-btn lr-btn--ghost" @click="copyLoginValue('code')">
                复制设备码
              </button>
              <button class="lr-btn lr-btn--ghost" @click="cancelLogin">取消</button>
            </div>
            <p class="lr-term__wait">
              <AppIcon name="spinner" :size="12" class="lr-icon-spin" />
              等待授权完成…期间请勿再点「登录」或重复发起：新的一次会作废当前这次。
            </p>
            <code class="lr-term__code lr-selectable">{{ auth.deviceCode }}</code>
          </div>

          <!-- 登录失败 -->
          <div v-else-if="auth.loginState === 'failed'" class="lr-term__device lr-term__device--failed">
            <p class="lr-term__devlabel">登录失败</p>
            <p class="lr-term__devdesc">{{ auth.loginError }}</p>
            <button class="lr-btn lr-btn--primary" @click="onBeginLogin">重试</button>
          </div>

          <!-- 未登录 -->
          <div v-else class="lr-term__device">
            <p class="lr-term__devlabel">使用设备码登录，本应用不接触你的账号密码</p>
            <button class="lr-btn lr-btn--primary lr-btn--lg" @click="onBeginLogin">
              <AppIcon name="external" :size="14" />
              登录飞书
            </button>
          </div>
        </div>
      </section>

      <!-- 环境卡 -->
      <section class="lr-card">
        <header class="lr-card__head">
          <span class="lr-card__title">运行环境</span>
          <button
            class="lr-btn lr-btn--secondary lr-term__recheck"
            :disabled="auth.refreshing"
            @click="onRefresh"
          >
            <AppIcon v-if="auth.refreshing" name="spinner" :size="12" class="lr-icon-spin" />
            {{ auth.refreshing ? "检测中…" : "重新检测" }}
          </button>
        </header>
        <div class="lr-card__body">
          <template v-if="rows.length > 0">
            <ul class="lr-term__checks">
              <li v-for="row in rows" :key="row.key" class="lr-term__check">
                <span class="lr-term__state" :class="`is-${row.state}`">
                  <AppIcon :name="ICON[row.state]" :size="14" />
                </span>
                <span class="lr-term__checkmain">
                  <span class="lr-term__checklabel">{{ row.label }}</span>
                  <span class="lr-term__checkdetail">{{ row.detail }}</span>
                </span>
                <button
                  v-if="row.action"
                  class="lr-btn lr-btn--secondary lr-term__fix"
                  :disabled="auth.refreshing || auth.installing"
                  @click="onRowAction(row)"
                >
                  {{ row.action }}
                </button>
              </li>
            </ul>

            <!-- lark-cli 安装方式：自动（带进度）/ 手动（复制命令） -->
            <div v-if="cliPanel" class="lr-term__clipanel">
              <template v-if="cliPanel === 'choose'">
                <div class="lr-term__cliopts">
                  <button
                    class="lr-btn lr-btn--primary"
                    :disabled="auth.installing"
                    @click="autoInstallCli"
                  >
                    <AppIcon name="download" :size="13" />
                    自动安装
                  </button>
                  <button class="lr-btn lr-btn--secondary" @click="manualInstallCli">
                    复制命令，手动安装
                  </button>
                </div>
                <p class="lr-term__clihint">自动安装约需几十秒，完成后自动重新检测</p>
              </template>
              <p v-else class="lr-term__clititle">
                <AppIcon name="spinner" :size="13" class="lr-icon-spin" />
                正在安装 lark-cli…
              </p>
            </div>

            <AppConfigGuide
              v-if="showAppGuide"
              :busy="auth.refreshing"
              @close="showAppGuide = false"
              @recheck="onRefresh"
            />
          </template>

          <p v-else class="lr-term__hint">
            {{ auth.refreshing ? "正在检测运行环境…" : "尚未检测，点击右上角「重新检测」" }}
          </p>

          <div v-if="extraErrors.length > 0" class="lr-term__errors">
            <p v-for="(e, i) in extraErrors" :key="i" class="lr-term__error">
              <AppIcon name="alert-circle" :size="13" />
              {{ e.component }}：{{ e.message }}
            </p>
          </div>
          <p v-if="auth.envError" class="lr-term__errors">
            <AppIcon name="alert-circle" :size="13" />
            体检失败：{{ auth.envError }}
          </p>
        </div>
      </section>

      <!-- 清除所有授权与信息（危险操作，仅用户显式点击触发） -->
      <section class="lr-card">
        <header class="lr-card__head">
          <span class="lr-card__title">清除所有授权与信息</span>
        </header>
        <div class="lr-card__body">
          <p class="lr-term__tip">
            删除本机全部授权与登录信息：飞书令牌、飞书应用绑定与过程缓存，
            以及隔离浏览器的整个 profile（豆包 / 飞书的登录态都在里面）。
            换账号后仍显示旧账号、或「飞书应用配置」怎么都配不对时，用它收尾重来。
          </p>
          <div class="lr-term__actions">
            <button class="lr-btn lr-btn--danger" @click="onPurgeAll">
              清除所有授权与信息
            </button>
          </div>
          <p class="lr-term__hint">
            导出设置（导出目录、并发数）与历史记录保留；已导出的本地文件不受影响。清完后需重新创建飞书应用并登录。
          </p>
        </div>
      </section>

      <!-- 图例说明 -->
      <section class="lr-card lr-term__legend">
        <div class="lr-card__body lr-term__legendbody">
          <span class="lr-term__legenddot is-ready" />环境正常，可直接导出；
          <span class="lr-term__legenddot is-warn" />有未登录或版本等提醒；
          <span class="lr-term__legenddot is-error" />缺依赖需先处理。
          仅缺音视频导出权限查询时仍可下载。重新授权不能改变分享者设置的下载限制。
          右上角状态胶囊与这里状态一致，点击胶囊可直达本页。
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.lr-term {
  overflow: auto;
  display: flex;
  flex-direction: column;
  gap: var(--lr-space-4);
  padding-right: var(--lr-space-1);
}

/* ---- 账号 ---- */
.lr-term__account {
  display: flex;
  align-items: center;
  gap: var(--lr-space-3);
}

.lr-term__avatar {
  width: 36px;
  height: 36px;
  border-radius: 50%;
  flex: none;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--lr-primary-soft);
  color: var(--lr-primary);
}

.lr-term__accountmain {
  display: flex;
  flex-direction: column;
  min-width: 0;
}

.lr-term__accountname {
  font-size: var(--lr-fs-body);
  font-weight: var(--lr-fw-medium);
}

.lr-term__accountsub {
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
}

.lr-term__tip {
  margin-top: var(--lr-space-3);
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
  line-height: var(--lr-lh-body);
}

/* 授权范围缺项：提示要能被一眼看到（黄色），而不是混在灰色说明里 */
.lr-term__tip.is-warn {
  color: var(--lr-warning, #d8860b);
}

.lr-term__actions {
  margin-top: var(--lr-space-4);
  display: flex;
  gap: var(--lr-space-2);
}

/* ---- 设备码登录 ---- */
.lr-term__device {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--lr-space-3);
  padding: var(--lr-space-4);
  border-radius: var(--lr-radius-lg);
  background: var(--lr-bg-subtle);
}

.lr-term__device--failed {
  background: var(--lr-danger-soft);
}

.lr-term__devlabel {
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-secondary);
}

.lr-term__devdesc {
  font-size: var(--lr-fs-secondary);
  color: var(--lr-danger);
  word-break: break-all;
  text-align: center;
}

.lr-term__code {
  font-family: var(--lr-font-mono);
  font-size: 18px;
  letter-spacing: 2px;
  color: var(--lr-text);
  word-break: break-all;
  max-width: 100%;
}

.lr-term__wait {
  display: flex;
  align-items: center;
  gap: var(--lr-space-2);
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
}

.lr-term__url {
  max-width: 100%;
  word-break: break-all;
  text-align: center;
  font-size: var(--lr-fs-mono);
  color: var(--lr-text-tertiary);
}

.lr-term__devops {
  display: flex;
  align-items: center;
  gap: var(--lr-space-2);
  flex-wrap: wrap;
  justify-content: center;
}

/* 授权二维码：后端本地渲染的 SVG，经 v-html 注入（scoped 样式需 :deep 才能命中） */
.lr-term__qr {
  width: 196px;
  height: 196px;
  padding: var(--lr-space-2);
  border-radius: var(--lr-radius-md);
  background: #fff;
  box-shadow: 0 1px 2px rgba(15, 23, 42, 0.1);
}

.lr-term__qr :deep(svg) {
  display: block;
  width: 100%;
  height: 100%;
}

.lr-term__qrnote {
  max-width: 440px;
  text-align: center;
  font-size: var(--lr-fs-secondary);
  line-height: 1.6;
  color: var(--lr-text-tertiary);
}

/* ---- 环境检查 ---- */
.lr-term__recheck {
  height: 26px;
  padding: 0 var(--lr-space-3);
  font-size: var(--lr-fs-secondary);
}

.lr-term__checks {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: var(--lr-space-2);
}

.lr-term__check {
  display: flex;
  align-items: center;
  gap: var(--lr-space-3);
  padding: var(--lr-space-3);
  border-radius: var(--lr-radius-md);
  background: var(--lr-bg-subtle);
}

.lr-term__state {
  display: inline-flex;
  flex: none;
}

.lr-term__state.is-ok {
  color: var(--lr-success);
}

.lr-term__state.is-warn {
  color: var(--lr-warning);
}

.lr-term__state.is-error {
  color: var(--lr-danger);
}

.lr-term__checkmain {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
}

.lr-term__checklabel {
  font-size: var(--lr-fs-body);
}

.lr-term__checkdetail {
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
  word-break: break-all;
}

.lr-term__fix {
  flex: none;
  height: 26px;
  padding: 0 var(--lr-space-3);
  font-size: var(--lr-fs-secondary);
}

/* ---- lark-cli 安装方式面板 ---- */
.lr-term__clipanel {
  margin-top: var(--lr-space-3);
  padding: var(--lr-space-3) var(--lr-space-4);
  border: 0.5px dashed var(--lr-border);
  border-radius: var(--lr-radius-md);
  background: var(--lr-bg-subtle);
}

.lr-term__cliopts {
  display: flex;
  align-items: center;
  gap: var(--lr-space-2);
}

.lr-term__clihint,
.lr-term__clititle {
  margin: var(--lr-space-2) 0 0;
  display: flex;
  align-items: center;
  gap: var(--lr-space-2);
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
}

.lr-term__hint {
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
}

.lr-term__errors {
  margin-top: var(--lr-space-3);
  display: flex;
  flex-direction: column;
  gap: var(--lr-space-1);
  padding: var(--lr-space-3) var(--lr-space-4);
  border-radius: var(--lr-radius-md);
  background: var(--lr-warning-soft);
  border: 0.5px solid var(--lr-warning-border);
  color: var(--lr-warning);
  font-size: var(--lr-fs-secondary);
}

.lr-term__error {
  display: flex;
  align-items: flex-start;
  gap: var(--lr-space-2);
  word-break: break-all;
}

/* ---- 图例 ---- */
.lr-term__legend {
  background: transparent;
  border-style: dashed;
}

.lr-term__legendbody {
  display: flex;
  align-items: center;
  gap: var(--lr-space-1);
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
  line-height: var(--lr-lh-body);
  flex-wrap: wrap;
}

.lr-term__legenddot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  display: inline-block;
  margin: 0 var(--lr-space-1) 0 var(--lr-space-2);
}

.lr-term__legenddot.is-ready {
  background: var(--lr-success);
}

.lr-term__legenddot.is-warn {
  background: var(--lr-warning);
}

.lr-term__legenddot.is-error {
  background: var(--lr-danger);
}
</style>
