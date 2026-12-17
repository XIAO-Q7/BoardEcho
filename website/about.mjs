import { arrow, shell, text } from './pages.mjs';

// Unscaled RGB captures from the bundled firmware, not a live simulation on this page.
function frame(file, label, alt) {
  return `<figure><img src="../${file}.png" alt="${alt}"><figcaption>${label}</figcaption></figure>`;
}

function scenarios(t) {
  const labs = [
    {
      id: 'u585-st7789-spi-dma',
      board: 'STM32U585CI · SPI1',
      title: t('屏幕一片黑，数据发出去了吗？', 'Blank screen. Did the bytes get out?'),
      preview:
        frame('spi-plasma', t('松开 KEY', 'KEY released'), t('彩色渐变图案', 'Color gradient')) +
        frame('spi-checker', t('按住 KEY', 'KEY held'), t('棋盘格图案', 'Checkerboard pattern')),
      action: t(
        '按住 KEY，虚拟 ST7789 会从渐变切到棋盘格。遇到黑屏，暂停查外设寄存器：GPDMA1 通道 0 的目标地址是否指向 SPI1 的发送寄存器 <code>SPI1_TXDR</code>？',
        'Hold KEY to switch the ST7789 from a gradient to a checkerboard. If the screen stays blank, pause and inspect the peripheral registers. Does GPDMA1 channel 0 target the SPI1 transmit register <code>SPI1_TXDR</code>?',
      ),
      observe: t(
        '不用接飞线。在逻辑分析仪依次添加 PA5（时钟）、PA7（数据）、PA4（片选），用 SPI 模式 0 解码波形。若片选拉低时能看到写显存命令 <code>0x2C</code> 和像素数据，再查屏幕接线和初始化。',
        'No probes needed. Add PA5 (clock), PA7 (data) and PA4 (chip select) in that order in Logic Analyzer. Decode the trace in SPI mode 0. If you see <code>0x2C</code> and pixel data with CS low, check display wiring and initialization next.',
      ),
      link: t('打开 SPI 刷屏实验', 'Open the SPI display lab'),
    },
    {
      id: 'f429-diagnostics-lab',
      board: 'STM32F429ZI · GPIO / FPU',
      title: t('引脚冲突，还是程序崩了？', 'Pin conflict or CPU fault?'),
      preview: `<div class="case-readout"><samp>PD4 = 0 &nbsp; bus_drv = 1</samp>
        <strong>${t('冲突', 'Conflict')} <b>X</b></strong><samp>0/0 → NaN &nbsp; FPSCR=1</samp></div>`,
      action: t(
        '只在仿真里试：打开 SW1，固件把 PD4 拉低，外部开关 bus_drv 仍输出高电平。红灯 LD3 亮起，PD4 的四态逻辑值变成 <code>X</code>（冲突）。打开「诊断」查看冲突记录。',
        'In simulation only, turn on SW1. Firmware drives PD4 low while bus_drv holds it high. The red LD3 lights up and PD4 reads <code>X</code> in four-state logic. Open Diagnostics to see the conflict.',
      ),
      observe: t(
        '按下 B1，或向 USART1 发送 <code>f</code>。浮点 0/0 得到 NaN，串口打印 FPSCR=1，程序仍在跑。关掉 SW1 后发 <code>c</code> 可切换冲突，发 <code>h</code> 可查看状态和帮助。',
        'Press B1 or send <code>f</code> to USART1. Floating-point 0/0 gives NaN, the log shows FPSCR=1 and the program keeps running. With SW1 off, send <code>c</code> to toggle the conflict or <code>h</code> for status and help.',
      ),
      link: t('打开白盒诊断实验', 'Open the diagnostics lab'),
    },
    {
      id: 'f429-imu-tilt-display',
      board: 'STM32F429ZI · I²C1',
      title: t('板子还没到，怎么调地平线？', 'No board yet. Does the horizon tilt?'),
      preview:
        frame('imu-level', t('水平', 'Level'), t('屏幕上的地平线居中放平', 'A level horizon on the display')) +
        frame('imu-tilt', t('向 +X 倾斜', 'Tilt +X'), t('屏幕上的地平线倾斜', 'The horizon tilts on the display')),
      action: t(
        '拖动 3D IMU，或调节加速度 X 滑块，看 ST7789 上的地平线怎么倾斜。用逻辑分析仪采集 PB8（SCL）和 PB9（SDA），看固件怎样通过 I²C1 读取 MPU-9250（地址 0x68）。',
        'Drag the 3D IMU or move the Accel X slider and watch the horizon tilt on the ST7789. Capture PB8 (SCL) and PB9 (SDA) in Logic Analyzer to see I²C1 reads from the MPU-9250 at address 0x68.',
      ),
      observe: t(
        '想比较两版固件，不必凭手感晃两次板子。每次先点「水平」，再点「向 +X 倾斜」，等画面稳定后对比串口读数和地平线斜率。',
        'To compare two builds, skip the guesswork of tilting a board by hand. Click Level, then Tilt +X for each build. Once the image settles, compare the serial readings and the slope of the horizon.',
      ),
      link: t('打开姿态仪实验', 'Open the IMU lab'),
    },
  ];
  return `<ol class="case-list">${labs.map((lab) => `<li>
    <div class="case-preview">${lab.preview}</div>
    <div class="case-copy">
      <small>${lab.board}</small><h3>${lab.title}</h3>
      <p>${lab.action}</p><p>${lab.observe}</p>
      <a class="about-link" href="../lab/?demo=${lab.id}">${lab.link} ${arrow}</a>
    </div>
  </li>`).join('')}</ol>`;
}

export function about(lang) {
  const t = text(lang);
  const title = t('关于 BoardEcho', 'About BoardEcho');
  const description = t(
    'BoardEcho 是一个嵌入式仿真平台。你可以在浏览器里搭一块虚拟电路板，运行给真实芯片编译的固件，检查程序和硬件是怎么配合的。',
    'BoardEcho is an embedded simulator. Build a virtual circuit in your browser, load firmware compiled for the actual chip and see how the program interacts with the hardware.',
  );
  const sections = [
    ['purpose', t('为什么做它', 'Why we built it')],
    ['scenarios', t('三个实战场景', 'Three hands-on labs')],
    ['principles', t('设计理念', 'Design principles')],
    ['limits', t('仿真的边界', 'Where simulation stops')],
  ];
  return shell(
    lang,
    'about',
    t('产品介绍与设计理念', 'Purpose and design'),
    description,
    `
    <article class="about">
      <div class="about-lead">
        <div class="eyebrow"><i></i>${t('真实固件。虚拟硬件。', 'Real firmware. Virtual hardware.')}</div>
        <h1>${title}</h1>
        <p>${description}</p>
        <nav aria-label="${t('本页内容', 'On this page')}">${sections.map(([id, label]) => `<a href="#${id}">${label}</a>`).join('')}</nav>
      </div>
      <section>
        <h2 id="purpose">${sections[0][1]}</h2>
        <div>
          <p>${t(
            '有时板子还没打样，驱动已经写了一半。有时板子就在手边，可上周同事遇到的故障，今天怎么也碰不到了。光看一份代码，很难还原当时的现场：接的是哪根线？上电多久按的键？串口最后吐出了什么？',
            'Sometimes a driver is half written before the first board comes back from the fab. Other times the board is right on your desk, yet the bug a teammate hit last week refuses to show up again. Source code alone won’t tell you which pin was wired, when the button was pressed or what came out of the serial port right before it failed.',
          )}</p>
          <p>${t(
            '我们希望，<strong>手边没有板子也能动手调程序，接手问题的人也能原样复现一遍。</strong>刚学单片机，接一个按键一盏灯就能看懂 GPIO 输入输出；写驱动时，板子还没回厂就能先验证芯片初始化顺序；和同事一起查 Bug 时，拿同一组输入重放一遍，一眼就能看出结果从哪一步开始分叉。',
            'We want you to be able to <strong>test firmware without a board on your desk, and hand bugs to a teammate so they can reproduce them as-is.</strong> If you’re learning MCUs, a button and an LED are enough to see how GPIO works. If you’re writing a driver, you can verify your init sequence before hardware arrives. When debugging as a team, replay the exact same inputs to spot the first step where behavior diverges.',
          )}</p>
        </div>
      </section>
      <section id="scenarios" aria-labelledby="labs-title">
        <h2 id="labs-title">${sections[1][1]}</h2>
        <p>${t(
          '下面的画面和读数来自仿真。选一个实验，工作台会载入固件和接线，点「运行」就能试。想看第一笔总线传输，先<a href="signals.html#bus">开始采集</a>，再运行。',
          'These images and readings come from simulation. Open a lab to load its firmware and wiring, then click Run. To catch the first bus transaction, <a href="signals.html#bus">start capturing</a> before you run.',
        )}</p>
        ${scenarios(t)}
        <p class="case-evidence">${t(
          '<strong>怎样留住第一次故障？</strong> 诊断示例的串口命令不会触发 CPU 故障。如果你自己的 Cortex-M 固件在处理串口输入时触发了故障，暂停后打开「诊断」，从<a href="debug.html#fault">异常历史</a>选第一条，查看 PC、LR、SP 和 CFSR，再点「导出证据」保存 JSON。',
          '<strong>How do you preserve the first fault?</strong> The diagnostics demo has no serial command that triggers a CPU fault. If your own Cortex-M firmware faults while processing serial input, pause, open Diagnostics and select the first entry in <a href="debug.html#fault">Fault history</a>. Check PC, LR, SP and CFSR, then click Export evidence to save the JSON.',
        )}</p>
      </section>
      <section>
        <h2 id="principles">${sections[2][1]}</h2>
        <div>
          <h3>${t('直接跑你手头的固件', 'Run the firmware you already build')}</h3>
          <p>${t(
            '只要芯片和用到的外设在支持范围内，直接加载工程编译出来的 <a href="firmware.html">ELF 文件</a>就行，不用专门为仿真改写代码。固件像在真芯片上一样读写寄存器，虚拟芯片和板外器件沿着接线传递信号。比如首页的按键只会拉高或拉低输入脚，灯亮不亮完全取决于固件有没有去驱动输出脚。',
            'As long as your chip and peripherals are supported, load the <a href="firmware.html">ELF file</a> straight from your usual build—no simulator-specific rewrite required. Your code reads and writes registers just like on real silicon, and signals travel across the wiring to virtual parts. On the home page, pressing the button only changes the input pin; whether the LED lights up is entirely up to your firmware.',
          )}</p>
          <h3>${t('让定位问题有迹可循', 'See what actually happened on the wires')}</h3>
          <p>${t(
            'DMA 搬完一行像素，不等于屏幕就收到了。暂停看外设寄存器，能确认芯片做了什么；用<a href="signals.html#bus">逻辑分析仪</a>看时钟、片选和数据，再对照屏幕，才能知道问题出在哪一段。',
            'A completed DMA transfer doesn’t prove the display received the pixels. Pause to inspect peripheral registers, then follow clock, chip select and data in the <a href="signals.html#bus">logic analyzer</a> and compare them with the display.',
          )}</p>
          <h3>${t('把“复现步骤”变成能直接跑的用例', 'Hand off a runnable repro, not a vague report')}</h3>
          <p>${t(
            '比如把按键按下和松开的时刻录下来，再写明输出脚应该怎样变化。把<a href="review.html">用例</a>和接线交给同事，对方用相同版本的工作台、原始固件和所需器件模块，就能按同一组输入复查。用例文件本身不含固件。',
            'Record when a button goes down and comes back up, then specify how the output pin should change. Share the <a href="review.html">test case</a> and wiring. A teammate can rerun the same inputs with the same workbench version, original firmware and required modules. The case itself contains no firmware.',
          )}</p>
          <h3>${t('本地运行，按需扩展', 'Run locally, extend as needed')}</h3>
          <p>${t(
            '仿真在浏览器本地执行，打开固件不会上传到服务器。你也可以<a href="install.html#static">自行部署</a>。缺一颗传感器，可以用 <a href="parts.html">Part SDK</a> 建模；想做一个像逻辑分析仪那样的调试面板，可以从 <a href="tools.html">Tool SDK</a> 入手。',
            'Simulation runs in your browser. Opening firmware doesn’t upload it to a server. You can also <a href="install.html#static">self-host the site</a>. Model a missing sensor with the <a href="parts.html">Part SDK</a> or build a panel like the logic analyzer with the <a href="tools.html">Tool SDK</a>.',
          )}</p>
          <p>${t(
            '跑回归测试时，可以直接用<a href="cli.html">命令行</a>批量执行用例。如果你习惯用 AI 助手协同调试，也可以接入本地 <a href="mcp.html">MCP 服务</a>，让它帮你跑指定实验并读取波形和串口结果。',
            'For regression suites, run cases from the <a href="cli.html">command line</a>. If you debug with an AI assistant, the local <a href="mcp.html">MCP server</a> lets your chosen client execute experiments and read back the results.',
          )}</p>
        </div>
      </section>
      <section>
        <h2 id="limits">${sections[3][1]}</h2>
        <div>
          <p>${t(
            '目前工作台一次只模拟一块开发板，内置 STM32F429ZI、STM32U585CI 和 ESP32-S3。选对芯片型号只是第一步，动工前记得先确认固件的启动方式和用到的外设都在<a href="support.html#targets">支持范围</a>内。',
            'Right now the workbench simulates one board at a time, with STM32F429ZI, STM32U585CI and ESP32-S3 built in. Picking the right chip is only step one—check that your firmware’s boot mode and peripherals are covered in the <a href="support.html#targets">compatibility scope</a>.',
          )}</p>
          <p>${t(
            '仿真可以查看数字波形、标出引脚冲突，或给传感器重复施加相同输入。屏幕排线上的信号质量、冲突电流和传感器的零点漂移，仍要在实板上测量。不要在真板上故意让两个输出脚对驱。',
            'Simulation can show digital traces, flag conflicting drivers and repeat sensor inputs. Display cable signal quality, contention current and sensor drift still need physical measurements. Never deliberately drive two real outputs against each other.',
          )}</p>
          <div class="actions"><a class="primary" href="../lab/?demo=f429-button-led-uart">${t('试试按键点灯', 'Try the button lab')} ${arrow}</a><a class="secondary" href="samples.html">${t('浏览全部示例', 'All examples')}</a></div>
        </div>
      </section>
    </article>`,
  );
}
