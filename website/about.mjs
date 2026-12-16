import { arrow, shell, text } from './pages.mjs';

// Recorded USART1 output from the three Part SDK encoder circuits, not a live terminal.
function encoderResults(t) {
  const runs = [
    [t('A 接 PD0，B 接 PD1', 'A to PD0, B to PD1'), 'R+-'],
    [t('把 A 和 B 对调', 'Swap A and B'), 'R-+'],
    [t('恢复原接线，再断开 B', 'Restore wiring, then disconnect B'), 'R'],
  ];
  return `<figure class="dial-results">
    <figcaption>${t('仿真记录', 'Simulation log')}<span>STM32F429ZI</span></figcaption>
    <table>
      <thead><tr><th scope="col">${t('旋钮接线', 'Encoder wiring')}</th><th scope="col">USART1</th></tr></thead>
      <tbody>${runs.map(([wiring, output]) => `<tr><th scope="row">${wiring}</th><td><samp>${output}</samp></td></tr>`).join('')}</tbody>
    </table>
    <div>${t('R 是启动标记。+ 和 − 是固件判断出的两个方向。', 'R marks startup. The firmware prints + or − for each direction it detects.')}</div>
  </figure>`;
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
    ['encoder', t('一个调试实例', 'A debugging example')],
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
            '有时板子还没打样，驱动已经写了一半。有时板子就在手边，可上周同事遇到的故障，今天怎么也碰不到了。光有一份代码，很难把当时的情况讲清楚：接的是哪根线？上电多久按的键？串口最后收到了什么？',
            'Sometimes the driver is half written before the first board arrives. Sometimes the board is right there, but the bug a colleague saw last week refuses to show up. The source code alone can’t tell you which pin was wired, when the button was pressed or what came through the serial port just before things went wrong.',
          )}</p>
          <p>${t(
            '我们希望，<strong>手边没有板子的人也能动手做实验，接手问题的人也能把它重做一遍。</strong>刚学单片机，可以从一盏灯看懂输入和输出。写驱动时，可以先检查芯片的初始化顺序。和同事排查故障时，可以拿同一组输入，找出结果从哪一步开始不同。',
            'We want you to be able to <strong>run an experiment without the board on your desk, then hand it to someone else to repeat.</strong> If you’re learning, a button and an LED are enough to explore inputs and outputs. If you’re writing a driver, you can check the initialization sequence before the board arrives. When debugging together, replay the same inputs and find the first place the results differ.',
          )}</p>
        </div>
      </section>
      <section class="about-example">
        <div>
          <h2 id="encoder">${t('旋钮转反了，先改代码吗？', 'The dial works backwards. Change the code?')}</h2>
          <p>${t(
            '旋转编码器有两根信号线，A 和 B。单片机看哪根线先变，就能判断转动方向。假如顺时针拧了一格，菜单却往上退了一项，可能是方向判断写反了，也可能只是两根线接反了。',
            'A rotary encoder has two signal lines, A and B. The chip can tell which way you turned the dial by which signal changes first. If a clockwise click moves the menu backwards, the decoder might be wrong. Or the two wires might be crossed.',
          )}</p>
          <p>${t(
            '我们用同一份固件做了三次仿真，每次都先顺时针转一格，再逆时针转一格。只对调两根线，串口里的正负号就换了顺序。断开 B 线，程序照常启动，却没报出方向。',
            'We ran the same firmware three times, turning the dial one click clockwise and one click back. Swapping the wires reversed the signs in the serial log. With B disconnected, the program still started but never reported a direction.',
          )}</p>
          <a class="about-link" href="parts.html#files">${t('用示例固件重做这个实验', 'Repeat this experiment')} ${arrow}</a>
        </div>
        ${encoderResults(t)}
      </section>
      <section>
        <h2 id="principles">${sections[2][1]}</h2>
        <div>
          <h3>${t('尽量沿用手里的固件', 'Start with the firmware you already have')}</h3>
          <p>${t(
            '在支持的板型和外设范围内，可以直接加载原工程编译出的 <a href="firmware.html">ELF 文件</a>。固件读写寄存器，虚拟芯片和板上的器件沿着接线交换信号。比如首页的按键只改变输入脚，灯亮不亮取决于程序有没有驱动输出脚。',
            'For a supported target and peripherals, load the <a href="firmware.html">ELF file</a> from your usual build. The firmware reads and writes registers, and the simulated chip exchanges signals with the devices you wire to it. On the home page, pressing the button changes only the input pin. The firmware decides whether to drive the LED.',
          )}</p>
          <h3>${t('让判断有依据', 'Show how a result came about')}</h3>
          <p>${t(
            '屏幕一片空白时，先看看芯片有没有发出时钟，再看屏幕的片选信号和收到的数据。工作台可以暂停、单步、看寄存器，也能用<a href="signals.html#bus">逻辑分析仪</a>把总线上的变化串起来。找到关键的一段操作后，还可以把它写成<a href="review.html">能反复执行的测试</a>，以后改了代码再跑一次。',
            'When a display stays blank, check for a clock signal, then look at chip select and the data on the wire. Pause, step through instructions and inspect registers, or use the <a href="signals.html#bus">logic analyzer</a> to follow a bus transaction. Once you know which inputs matter, turn them into a <a href="review.html">repeatable test</a> for the next build.',
          )}</p>
          <h3>${t('让同事也能重现问题', 'Give the next person a test they can run')}</h3>
          <p>${t(
            '比起一句“旋钮方向反了”，一份能重跑的记录更有用。上面的<a href="parts.html#check">编码器用例</a>写明了什么时候转、往哪边转、哪些引脚应该变化。把用例和接线图交给同事，对方另备同一份固件和器件模块，就能用同版工作台复查两次转动的结果。',
            'A runnable test tells a colleague more than “the dial runs backwards”. The <a href="parts.html#check">encoder case</a> specifies when to turn the dial, which way to turn it and which pins should change. Share the case and wiring diagram. With the matching firmware and device module supplied separately, a colleague can repeat both turns on the same workbench version.',
          )}</p>
          <h3>${t('由你决定在哪里运行、怎样扩展', 'Choose where to run it and what to add')}</h3>
          <p>${t(
            '网页版的仿真在你的电脑上运行，打开本地固件不需要上传。你也可以<a href="install.html#static">自己部署网页</a>。上面的旋钮用 <a href="parts.html">Part SDK</a> 编写，逻辑分析仪用的是 <a href="tools.html">Tool SDK</a>。如果项目里缺一颗器件，或者你想换一种方式看数据，可以从这两个例子改起。',
            'The browser runs the simulation on your computer. Opening local firmware doesn’t require uploading it. You can also <a href="install.html#static">host the site yourself</a>. The encoder above uses the <a href="parts.html">Part SDK</a>, and the logic analyzer uses the <a href="tools.html">Tool SDK</a>. Both are starting points for adding a missing device or building a different view of your data.',
          )}</p>
          <p>${t(
            '跑回归测试时，可以从<a href="cli.html">命令行</a>执行用例。习惯用 AI 辅助调试的开发者，也可以通过本地 <a href="mcp.html">MCP 服务</a>，让自己选的客户端运行指定实验、查阅结果。',
            'For regression testing, run cases from the <a href="cli.html">command line</a>. If you use an AI assistant, the local <a href="mcp.html">MCP server</a> lets your chosen client run the experiments you specify and inspect the results.',
          )}</p>
        </div>
      </section>
      <section>
        <h2 id="limits">${sections[3][1]}</h2>
        <div>
          <p>${t(
            '目前工作台一次模拟一块板，内置 STM32F429ZI、STM32U585CI 和 ESP32-S3。选对型号只是第一步，还得看固件的启动方式和用到的外设是否在<a href="support.html#targets">支持范围</a>内。',
            'The workbench simulates one board at a time. Built-in targets are STM32F429ZI, STM32U585CI and ESP32-S3. Even with the right chip selected, check that the model <a href="support.html#targets">supports the boot path and peripherals</a> your firmware needs.',
          )}</p>
          <p>${t(
            '回到那个旋钮：仿真能帮你判断接反两根线会发生什么。至于手里这只旋钮的触点会抖多久、板上的干扰会不会引起误计数，还是要接上实物去量。',
            'Back to the dial: simulation can show what happens when the wires are swapped. To find out how long the contacts on your particular encoder bounce, or whether electrical noise causes extra counts, measure the real board.',
          )}</p>
          <div class="actions"><a class="primary" href="../lab/?demo=f429-button-led-uart">${t('试试按键点灯', 'Try the button lab')} ${arrow}</a><a class="secondary" href="samples.html">${t('浏览全部示例', 'All examples')}</a></div>
        </div>
      </section>
    </article>`,
  );
}
