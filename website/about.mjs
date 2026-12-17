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
      title: t('屏幕一片黑，数据到底发出去没有？', 'Blank screen. Did the data go out?'),
      preview:
        frame('spi-plasma', t('松开 KEY', 'KEY released'), t('彩色渐变图案', 'Color gradient')) +
        frame('spi-checker', t('按住 KEY', 'KEY held'), t('棋盘格图案', 'Checkerboard pattern')),
      action: t(
        '屏幕点不亮时，最烦的是分不清错在 DMA 配置、总线时序还是屏幕初始化。在 BoardEcho 里不用焊飞线架逻辑分析仪，暂停就能核对外设和 DMA 寄存器，再切到内置逻辑分析仪看 SPI 波形和写显存命令，一路对照到虚拟 ST7789 画面——卡在哪一层一眼就能看穿。',
        'When a display stays blank, it is hard to tell whether DMA, bus timing or display init is to blame. In BoardEcho you skip the jumper wires: pause to inspect peripheral and DMA registers, decode the SPI trace and pixel writes in the built-in logic analyzer, and compare straight against the virtual ST7789.',
      ),
      observe: t(
        '点进实验按住 KEY，就能实时切换图案，并对照每一次刷屏传输。',
        'Open the lab and hold KEY to switch patterns live while following each screen transfer.',
      ),
      link: t('打开 SPI 刷屏实验', 'Open the SPI display lab'),
    },
    {
      id: 'f429-diagnostics-lab',
      board: t('STM32F429ZI · 诊断与异常', 'STM32F429ZI · Diagnostics'),
      title: t('真板不敢试的冲突和异常，在仿真里放心查', 'Test pin conflicts and faults safely'),
      preview: `<div class="case-readout"><samp>PD4 = 0 &nbsp; EXT = 1</samp>
        <strong>${t('冲突', 'Conflict')} <b>X</b></strong><samp>0/0 → NaN &nbsp; FPSCR=1</samp></div>`,
      action: t(
        '两个输出引脚互相对顶，在真板上不敢随便试，轻则读数错乱、重则烧坏 IO；在仿真里拨一下开关就能安全复现，引脚会直接标出四态冲突 <code>X</code> 并记进诊断日志。遇到浮点 0/0 等未崩溃的异常，也能从串口和状态标志（NaN、FPSCR）看清程序仍在运行。',
        'Two outputs fighting on one pin is risky on real hardware, where it can corrupt readings or damage an IO. In simulation, flipping a switch reproduces it safely: the pin flags four-state conflict <code>X</code> in the diagnostics log. Non-fatal events like floating-point 0/0 (NaN, FPSCR) also show up clearly while the firmware keeps running.',
      ),
      observe: t(
        '当你自己的 Cortex-M 固件真的触发 HardFault 或 MemManage 时，诊断面板会留住<a href="debug.html#fault">第一条异常现场</a>（PC、LR、SP、CFSR），支持一键导出 JSON 交给同事复查。',
        'When your own Cortex-M firmware actually hits a HardFault or MemManage, Diagnostics keeps the <a href="debug.html#fault">first fault record</a> (PC, LR, SP, CFSR) and exports a JSON report for teammates to review.',
      ),
      link: t('打开白盒诊断实验', 'Open the diagnostics lab'),
    },
    {
      id: 'f429-imu-tilt-display',
      board: t('STM32F429ZI · 姿态传感器', 'STM32F429ZI · IMU sensor'),
      title: t('板子还没到，怎么调姿态仪和滤波算法？', 'Tune an IMU display before the board arrives'),
      preview:
        frame(
          'imu-level',
          t('水平', 'Level'),
          t('屏幕上的地平线居中放平', 'A level horizon on the display'),
        ) +
        frame(
          'imu-tilt',
          t('向 +X 倾斜', 'Tilt +X'),
          t('屏幕上的地平线倾斜', 'The horizon tilts on the display'),
        ),
      action: t(
        '靠手晃开发板测传感器，杜邦线容易松，而且每次晃的角度不一样，改完滤波参数根本没法公平对比。在这里直接拖动 3D 姿态模块，或一键切换「水平 / 向 +X 倾斜」，就能给同一组可重复的输入。',
        'Tilting a real board by hand loosens jumper wires and never repeats the exact same angle, making filter tuning hard to compare. Drag the 3D IMU here—or switch between Level and Tilt +X—to feed repeatable inputs every time.',
      ),
      observe: t(
        '你可以同步观察 I²C 传感器通信、串口读数和 ST7789 屏幕上的地平线偏角，板子回厂前就能把驱动和显示调顺。',
        'Watch the I²C sensor traffic, serial readings and the artificial horizon on the ST7789 together, and dial in your driver before hardware arrives.',
      ),
      link: t('打开姿态仪实验', 'Open the IMU lab'),
    },
  ];
  return `<ol class="case-list">${labs
    .map(
      (lab) => `<li>
    <div class="case-preview">${lab.preview}</div>
    <div class="case-copy">
      <small>${lab.board}</small><h3>${lab.title}</h3>
      <p>${lab.action}</p><p>${lab.observe}</p>
      <a class="about-link" href="../lab/?demo=${lab.id}">${lab.link} ${arrow}</a>
    </div>
  </li>`,
    )
    .join('')}</ol>`;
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
            '仿真可以查看数字波形、标出引脚冲突，或给传感器重复施加相同输入。屏幕排线上的信号质量、冲突电流和传感器的零点漂移，仍要在实板上测量——请勿在真板上故意让两个输出引脚互相短接。',
            'Simulation can show digital traces, flag conflicting drivers and repeat sensor inputs. Display cable signal quality, contention current and sensor drift still need physical measurements—never deliberately short two real outputs against each other.',
          )}</p>
          <div class="actions"><a class="primary" href="../lab/?demo=f429-button-led-uart">${t('试试按键点灯', 'Try the button lab')} ${arrow}</a><a class="secondary" href="samples.html">${t('浏览全部示例', 'All examples')}</a></div>
        </div>
      </section>
    </article>`,
  );
}
