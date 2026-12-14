<script setup lang="ts">
// ============================================================================
// SettingsView —— 设置页
//
// 表单：默认输出目录（DirPicker + preflight）、图片并发数（1–32）、是否下载图片
// 读写：api/settings.ts + stores/settings.ts；展示 SettingsStatus.warning
//       （配置损坏时后端会备份原文件、恢复默认设置，并通过该字段给出警告）
//
// 保存按钮：把当前 settings 草稿写盘；恢复默认：把草稿重置为 DEFAULT，再写盘。
// ============================================================================

import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { useSettingsStore, DEFAULT_SETTINGS } from "../stores/settings";
import DirPicker from "../components/DirPicker.vue";
import AppIcon from "../components/AppIcon.vue";
import { message } from "../composables/useMessage";
import { resetOnboarded } from "../router";
import {
  checkForUpdate,
  downloadAndInstallUpdate,
  getCurrentVersion,
  type UpdateProgress,
} from "../api/updater";

const settings = useSettingsStore();
const router = useRouter();

/** 手动重新运行新手引导：清除标记后跳转引导页 */
function rerunOnboarding() {
  resetOnboarded();
  router.push("/onboarding");
}

const saving = ref(false);
/** 保存成功的瞬时内联反馈（替代无处安放的 toast） */
const flashText = ref("");
let flashTimer: number | undefined;

function flashSaved(text: string) {
  flashText.value = text;
  if (flashTimer) window.clearTimeout(flashTimer);
  flashTimer = window.setTimeout(() => {
    flashText.value = "";
  }, 1600);
}

onBeforeUnmount(() => {
  if (flashTimer) window.clearTimeout(flashTimer);
});

async function onSave() {
  if (saving.value) return;
  saving.value = true;
  try {
    await settings.save();
    flashSaved("保存成功");
  } catch (err) {
    // 写盘失败：settings.warning 已同步，顶部告警横幅会展示具体原因
    console.warn("[settings] 保存失败:", err);
  } finally {
    saving.value = false;
  }
}

async function onReset() {
  if (saving.value) return;
  saving.value = true;
  try {
    await settings.save({ ...DEFAULT_SETTINGS });
    flashSaved("保存成功");
  } catch (err) {
    console.warn("[settings] 恢复默认失败:", err);
  } finally {
    saving.value = false;
  }
}

/** 用对话框选了新目录：先做可写性预检，让「可用空间/错误」立刻刷新 */
function onDirPick(path: string) {
  void settings.refreshPreflight(path);
}

// ---- 软件更新 ----
const checking = ref(false);
const installing = ref(false);
const checkError = ref("");
const currentVersion = ref("");
const nextVersion = ref("");
type UpdateUiState = "idle" | "fresh" | "hasUpdate";
const updateState = ref<UpdateUiState>("idle");
const installProgress = ref<UpdateProgress | null>(null);

const installPercent = computed(() => {
  const p = installProgress.value;
  if (!p || !p.total) return null;
  return p.total > 0 ? Math.min(100, Math.round((p.downloaded / p.total) * 100)) : 0;
});

async function onCheckUpdate() {
  if (checking.value || installing.value) return;
  checking.value = true;
  updateState.value = "idle";
  checkError.value = "";
  try {
    const result = await checkForUpdate();
    currentVersion.value = result.currentVersion;
    if (result.kind === "available") {
      nextVersion.value = result.nextVersion;
      updateState.value = "hasUpdate";
    } else if (result.kind === "error") {
      checkError.value = result.message;
    } else {
      updateState.value = "fresh";
    }
  } finally {
    checking.value = false;
  }
}

async function onInstallUpdate() {
  if (installing.value) return;
  installing.value = true;
  installProgress.value = { downloaded: 0, finished: false };
  checkError.value = "";
  try {
    await downloadAndInstallUpdate((progress) => {
      installProgress.value = progress;
    });
    // mac / Linux：安装完成并 relaunch，正常不会走到这里之外；若到达则说明没触发重启
    message.info("新版本已安装，应用即将重启");
  } catch (err) {
    checkError.value = err instanceof Error ? err.message : String(err);
    message.warning("更新失败，请稍后重试");
  } finally {
    installing.value = false;
  }
}

onMounted(async () => {
  await settings.load();
  const version = await getCurrentVersion();
  if (version) currentVersion.value = version;
});
</script>

<template>
  <div class="lr-page">
    <header class="lr-page__head">
      <h1 class="lr-page__title">设置</h1>
      <p class="lr-page__desc">导出行为与输出位置</p>
    </header>

    <div class="lr-page__body lr-settings">
      <p v-if="settings.warning" class="lr-settings__warning">
        <AppIcon name="alert-circle" :size="14" />
        {{ settings.warning }}
      </p>

      <section class="lr-card">
        <header class="lr-card__head">
          <span class="lr-card__title">输出位置</span>
        </header>
        <div class="lr-card__body">
          <div class="lr-field">
            <span class="lr-field__label">默认输出目录</span>
            <DirPicker
              v-model="settings.settings.output_dir"
              :available-text="settings.availableText"
              @pick="onDirPick"
            />
            <span class="lr-field__hint">
              每次导出会在该目录下新建以知识库名命名的子目录，同名不会覆盖
            </span>
          </div>
        </div>
      </section>

      <section class="lr-card">
        <header class="lr-card__head">
          <span class="lr-card__title">导出行为</span>
        </header>
        <div class="lr-card__body lr-settings__group">
          <label class="lr-settings__switch">
            <input v-model="settings.settings.download_images" type="checkbox" />
            <span class="lr-settings__switchtext">
              下载文档中的图片
              <em class="lr-settings__hint">
                关闭后 Markdown 图片保留原始链接
              </em>
            </span>
          </label>

          <div class="lr-field">
            <span class="lr-field__label">
              图片并发下载数
              <b class="lr-settings__value">{{ settings.settings.concurrency }}</b>
            </span>
            <input
              v-model.number="settings.settings.concurrency"
              type="range"
              min="1"
              max="32"
              class="lr-settings__range"
            />
            <span class="lr-field__hint">范围 1–32，网络较差时调低更稳</span>
          </div>

          <label class="lr-settings__switch">
            <input v-model="settings.settings.download_videos" type="checkbox" />
            <span class="lr-settings__switchtext">
              下载文档中的原视频
              <em class="lr-settings__hint">
                视频保存到文档旁的 _videos 文件夹。关闭后正文保留视频名称，独立的文件附件仍按选择下载。
              </em>
            </span>
          </label>

          <label class="lr-settings__switch">
            <input v-model="settings.settings.download_audio" type="checkbox" />
            <span class="lr-settings__switchtext">
              下载文档中的原音频
              <em class="lr-settings__hint">
                录音、音乐等音频原件保存到文档旁的 _audio 文件夹。关闭后正文保留音频名称。
              </em>
            </span>
          </label>

          <label class="lr-settings__switch">
            <input v-model="settings.settings.export_pure_data" type="checkbox" />
            <span class="lr-settings__switchtext">
              表格导出为纯数据
              <em class="lr-settings__hint">
                开启后电子表格只写算好的值（不保留公式与样式），适合喂给脚本 / 其他系统；
                关闭时优先官方导出版式——公式保留为公式，Excel / WPS / 飞书打开会自行算出结果，
                但不执行公式的程序读到的是空
              </em>
            </span>
          </label>
        </div>
      </section>

      <section class="lr-card">
        <header class="lr-card__head">
          <span class="lr-card__title">软件更新</span>
        </header>
        <div class="lr-card__body lr-settings__update">
          <div class="lr-settings__updateinfo">
            <div class="lr-settings__updatever">
              当前版本 <b class="lr-mono">v{{ currentVersion || "—" }}</b>
            </div>

            <p v-if="checking" class="lr-settings__updatehint">
              <AppIcon name="spinner" :size="12" class="lr-icon-spin" />
              正在检查 GitHub 上的新版本…
            </p>
            <p
              v-else-if="updateState === 'fresh'"
              class="lr-settings__updatehint lr-settings__updatehint--ok"
            >
              <AppIcon name="check-circle" :size="12" />
              已是最新版本
            </p>
            <p
              v-else-if="updateState === 'hasUpdate'"
              class="lr-settings__updatehint lr-settings__updatehint--has"
            >
              <AppIcon name="refresh" :size="12" />
              发现新版本 v{{ nextVersion }}，点右侧按钮下载安装。
            </p>
            <p v-else-if="checkError" class="lr-settings__updatehint lr-settings__updatehint--err">
              {{ checkError }}（可稍后重试）
            </p>
            <p v-else class="lr-settings__updatehint">
              版本信息来自 GitHub Releases；Windows/Linux 均可自动更新，macOS 需在系统设置中放行。
            </p>
          </div>

          <!-- 安装进度（替代按钮区） -->
          <div v-if="installing" class="lr-settings__install">
            <span class="lr-settings__installtext">
              <AppIcon name="spinner" :size="12" class="lr-icon-spin" />
              正在下载 v{{ nextVersion }}
              <template v-if="installPercent !== null">（{{ installPercent }}%）</template>
            </span>
            <div class="lr-settings__barbox">
              <div
                class="lr-settings__barfill"
                :style="{ width: `${installPercent ?? 0}%` }"
              />
            </div>
            <span class="lr-settings__installhint">
              下载完成后会自动安装并重启应用，期间请勿关闭窗口
            </span>
          </div>

          <div v-else class="lr-settings__updateops">
            <button
              v-if="updateState === 'hasUpdate'"
              class="lr-btn lr-btn--primary"
              :disabled="checking"
              @click="onInstallUpdate"
            >
              <AppIcon name="download" :size="13" />
              下载并安装 v{{ nextVersion }}
            </button>
            <button
              v-else
              class="lr-btn lr-btn--secondary"
              :disabled="checking"
              @click="onCheckUpdate"
            >
              <AppIcon v-if="checking" name="spinner" :size="12" class="lr-icon-spin" />
              {{ checking ? "检查中…" : "检查更新" }}
            </button>
          </div>
        </div>
      </section>

      <section class="lr-card">
        <header class="lr-card__head">
          <span class="lr-card__title">新手引导</span>
        </header>
        <div class="lr-card__body lr-settings__onboard">
          <span class="lr-settings__onboardhint">重新查看环境配置与登录的引导流程</span>
          <button class="lr-btn lr-btn--secondary" @click="rerunOnboarding">
            <AppIcon name="refresh" :size="13" />
            重新运行引导
          </button>
        </div>
      </section>

      <div class="lr-settings__footer">
        <button class="lr-btn lr-btn--secondary" :disabled="saving" @click="onReset">
          恢复默认
        </button>
        <button class="lr-btn lr-btn--primary" :disabled="saving" @click="onSave">
          {{ saving ? "保存中…" : flashText || "保存" }}
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.lr-settings {
  overflow: auto;
  display: flex;
  flex-direction: column;
  gap: var(--lr-space-4);
  padding-right: var(--lr-space-1);
}

.lr-settings__onboard {
  display: flex;
  align-items: center;
  gap: var(--lr-space-3);
}

.lr-settings__onboardhint {
  flex: 1;
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
}

.lr-settings__warning {
  display: flex;
  align-items: center;
  gap: var(--lr-space-2);
  padding: var(--lr-space-3) var(--lr-space-4);
  border-radius: var(--lr-radius-md);
  background: var(--lr-warning-soft);
  border: 0.5px solid var(--lr-warning-border);
  color: var(--lr-warning);
  font-size: var(--lr-fs-secondary);
}

.lr-settings__group {
  display: flex;
  flex-direction: column;
  gap: var(--lr-space-5);
}

.lr-settings__switch {
  display: flex;
  align-items: flex-start;
  gap: var(--lr-space-3);
  cursor: pointer;
}

.lr-settings__switch input {
  margin-top: 2px;
  accent-color: var(--lr-primary);
  cursor: pointer;
}

.lr-settings__switchtext {
  display: flex;
  flex-direction: column;
  gap: var(--lr-space-1);
  font-size: var(--lr-fs-body);
}

.lr-settings__hint {
  font-style: normal;
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
}

.lr-settings__value {
  color: var(--lr-primary);
  font-weight: var(--lr-fw-medium);
}

.lr-settings__range {
  width: 100%;
  accent-color: var(--lr-primary);
  cursor: pointer;
}

.lr-settings__footer {
  display: flex;
  justify-content: flex-end;
  gap: var(--lr-space-2);
}

/* ---- 软件更新 ---- */
.lr-settings__update {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--lr-space-4);
}

.lr-settings__updateinfo {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: var(--lr-space-1);
}

.lr-settings__updatever {
  font-size: var(--lr-fs-body);
}

.lr-settings__updatever b {
  color: var(--lr-text-secondary);
  font-weight: var(--lr-fw-medium);
}

.lr-settings__updatehint {
  margin: 0;
  display: inline-flex;
  align-items: center;
  gap: var(--lr-space-1);
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
  line-height: 1.5;
  word-break: break-all;
}

.lr-settings__updatehint--ok {
  color: var(--lr-success);
}

.lr-settings__updatehint--has {
  color: var(--lr-primary);
}

.lr-settings__updatehint--err {
  color: var(--lr-danger);
}

.lr-settings__updateops {
  flex: none;
}

.lr-settings__install {
  flex: none;
  width: min(360px, 60%);
  display: flex;
  flex-direction: column;
  gap: var(--lr-space-2);
}

.lr-settings__installtext {
  display: inline-flex;
  align-items: center;
  gap: var(--lr-space-1);
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-secondary);
}

.lr-settings__barbox {
  height: 6px;
  border-radius: 3px;
  background: var(--lr-bg-active);
  overflow: hidden;
}

.lr-settings__barfill {
  height: 100%;
  border-radius: 3px;
  background: var(--lr-primary);
  transition: width 0.15s ease-out;
}

.lr-settings__installhint {
  font-size: var(--lr-fs-secondary);
  color: var(--lr-text-tertiary);
}
</style>
