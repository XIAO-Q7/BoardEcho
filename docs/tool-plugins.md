# BoardEcho Tool SDK v1 · 工作台插件

新增 [逻辑分析仪、总线订阅及引脚菜单](logic-analyzer.md)。`ctx.signals.subscribe` 订阅仿真边沿而非界面快照，`ctx.pinAction` 注册画布引脚操作。两者随插件作用域释放。参见完全通过公开 SDK 实现的 [逻辑分析仪源码](../packages/workbench-ui/src/plugins/logic-analyzer.mjs)。

**Circuit → 底部 Plugins → Load local plugin**。选择自己信任的 `.mjs` 或 `.js`。这是直接在当前页面内执行的 ES 模块，不是沙箱。模块导入（包括顶层代码）先于清单检查，插件可以访问工作台数据、会话控制和页面可用的网络等能力。只加载你确认过的代码。不会扫描工程目录自动加载 JS。

## 两个可以直接用的例子

异常与串口监视同样走公开接口，见 [只读取证与代次校验](faults-and-uart.md)。

- [Session Meter](../examples/plugins/session-meter.mjs)：直接加载，点底部 Session Meter，单步或运行，观察 PC、执行量、位置和虚拟时间。关闭页签即解除订阅，不自己轮询内核。
- [Flash Reader](../examples/plugins/flash-reader.mjs)：先在 Plugins 禁用 Memory Viewer，保留 Flash Map，再加载示例。在 Debug & Inspect → Flash map 选择扇区或分区，显示前 16 个字节。官方查看器和这个示例都提供 `memory.open`，一次只启用一个。恢复时先卸载或禁用示例，再启用 Memory Viewer。没有接收者时仍可浏览地图、导出整区，跳转按钮不可用。

复制任一文件，修改 `id`、`title`、面板 ID 和展示逻辑，保存为单文件即可加载。更新时卸载旧版再选新文件，不需重编工作台。外部模块通过 Blob URL 加载，不能从本地相对路径导入相邻文件。TypeScript 或框架工程请将运行时依赖打成单个 ESM；SDK 类型只用 `import type` 或 JSDoc，不要在运行时导入 npm 包。SDK 不是一份复制的协议：[类型和注册表](../packages/protocol/src/plugins.ts) 与 [会话定义](../packages/protocol/src/types.ts) 均从 `@boardecho/protocol` 导出。

## 模块约定

```js
export default {
  id: 'lab.counter', title: 'Counter', version: '1.0.0', sdk: 1,
  activate(plugin) {
    plugin.panel({
      id: 'lab.count', slot: 'dock', title: 'Counter',
      mount(root, ctx) {
        ctx.host.onState(s => { root.textContent = `Executed: ${s.executed}`; });
      },
    });
  },
};
```

- 必填 `id`、`title`、插件自身的 `version` 字符串、整数 `sdk: 1` 和同步 `activate(ctx)`。ID 区分大小写，由英数字开头，可包含 `._-`。插件、面板和命令有各自独立的唯一 ID 空间。重复 ID、版本不支持或启动异常均会报错；失败的注册会撤回，不覆盖已有提供者。
- 插件启用时调用 `activate`，停用后再次启用会创建新上下文。`ctx.panel({id,title,slot,mount,...})` 注册界面。`dock` 是底部新标签；`inspect` 位于 Debug & Inspect，要求有匹配目标的已加载快照。按 `order` 升序排列，默认 100。可用同步纯函数 `visible(view)` 和 `badge(view)` 决定显示和计数。不要在这些函数发 RPC 或修改状态。`ctx.open(id)` 按标签 ID 切换，`Debug & Inspect` 为组合标签名。
- `mount(root, ctx)` 的上下文只属于本次面板实例。正常情况下，切走页签就销毁面板；`dock` 可声明 `keepAlive:true` 保留表单，此时即使不可见仍保持挂载。目标切换会重新挂载面板，`inspect` 还会在加载代次切换时重建。插件级状态跨面板存在。把需要常驻的订阅放在 `activate`，只在显示时需要的订阅放在 `mount`。
- `activate`、`mount` 同步返回清理函数或者不返回，不能声明为 `async`。异步请求在内部启动，响应后检查 `ctx.signal.aborted` 和原会话身份。`ctx.onDispose(fn)` 可登记定时器、额外 DOM、外部资源等的释放函数；`ctx.signal` 可直接用于 DOM 事件。SDK 自动清理通过当前上下文注册的面板、命令及四类宿主订阅；不自动撤销手工操作 DOM、已提交的输入或任意 JS 副作用。面板销毁先于插件退出，清理函数按反序执行。
- `ctx.command(id, handler)` 注册命令，`ctx.has(id)` 查询，`await ctx.call(id, payload)` 调用。处理函数可以返回 Promise；提供者不存在、调用者已释放或调用期间命令被撤换时调用失败。使用 `ctx.error(e)` 将错误交给工作台。SDK 返回的注册取消函数可提前调用，重复调用不重复释放。

## 读取和控制

`ctx.view()` 取得当前工作台视图：`meta` 为所选板，`snapshot` 可能为空，`controlled` 表示断开、切换中或调试器占用等；另有 `firmware`、`kernelVersion`、`uart`、`diagnostics`、`tab`、`clear` 和 `replayed`。获取实际加载配置用 `ctx.host.lastLoad`，不要用下一次启动的草稿设置推断已加载硬件。宿主与内核支持范围见 `ctx.host.capabilities`、`await ctx.host.describe()`。普通 DOM 面板用事件驱动刷新，`view()` 本身不向 DOM 推送更新。

| 需求 | 同一个公开上下文中的入口 |
| --- | --- |
| 监听状态、显示帧、能力变化和错误 | `ctx.host.onState / onFrame / onCapabilities / onError`，已有状态可能立即回调 |
| 存储布局和内容 | `ctx.host.inspect({kind:'flash_map', generation, position})` 或 `inspect({kind:'memory', space, addr, len, core_id, generation, position})` |
| 调试与运行 | `inspect` 的 `registers`、`core_registers`、`symbols`、`pin_levels` 等种类视目标而定；`breakpoint`、`step`、`run`、`pause`、`resume`、`reset`、`sendInput` 走原会话 |
| 器件 | 支持器件插件的宿主可以调用 `registerPartPlugin`，遵守既有硬件装载、卸载与重载规则；工具卸载不等于拔掉已接线器件 |

`memory.open` 的参数是 `MemorySelection`：`{addr, size, space, generation, position}`，STM32 为 `cpu` 绝对地址，S3 为 `nor` 物理偏移。仅在停机且不受 GDB 控制的有效位置读取。普通读取一次最多 65536 字节，寄存器需四字节对齐且最多 256 字节。跨块读取请每块重查代次、位置和加载对象，不能拼接两个停点的数据。观察代码不要调用运行控制去“刷新”数据。UI 时钟不能替代硬件虚拟时钟。

## 生命周期与范围

- 浏览器 Worker 与本地 Bridge（WASM、原生单板）共用工具接口。VS Code Webview 使用同一组内置插件，不改变原 CSP，不引入本地 JS 加载。
- 内置插件随构建打包，可分别启停；浏览器存储可用时会按站点记住禁用项。外部插件可以禁用、启用或卸载，保留到本次工作台被销毁为止；刷新页面后必须重新选择文件。卸载移除工作台注册，不删除源文件。加载不可信代码后仅卸载不能保证撤回它执行过的操作。
- UI 工具与 `.part.wasm` 是两种执行模型。原有虚拟器件继续使用画布入口，由仿真器按虚拟时间处理。SDK v1 没有引入工具市场、后台进程、外部自动安装或新的硬件仿真语义。
- 仓库内开发：完成 README 的首次构建后运行 `npm test`。独立示例可直接在浏览器加载，不依赖开发服务。
