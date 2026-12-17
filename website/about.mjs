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
            '有时板子还没打样，驱动已经写了一半。有时板子就在手边，可上周同事遇到的故障，今天怎么也碰不到了。光看一份代码，很难还原当时的现场：接的是哪根线？上电多久按的键？串口最后吐出了什么？',
            'Sometimes a driver is half written before the first board comes back from the fab. Other times the board is right on your desk, yet the bug a teammate hit last week refuses to show up again. Source code alone won’t tell you which pin was wired, when the button was pressed or what came out of the serial port right before it failed.',
          )}</p>
          <p>${t(
            '我们希望，<strong>手边没有板子也能动手调程序，接手问题的人也能原样复现一遍。</strong>刚学单片机，接一个按键一盏灯就能看懂 GPIO 输入输出；写驱动时，板子还没回厂就能先验证芯片初始化顺序；和同事一起查 Bug 时，拿同一组输入重放一遍，一眼就能看出结果从哪一步开始分叉。',
            'We want you to be able to <strong>test firmware without a board on your desk, and hand bugs to a teammate so they can reproduce them as-is.</strong> If you’re learning MCUs, a button and an LED are enough to see how GPIO works. If you’re writing a driver, you can verify your init sequence before hardware arrives. When debugging as a team, replay the exact same inputs to spot the first step where behavior diverges.',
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
            '我们用同一份固件跑了三次仿真，每次都先顺时针拧一格、再逆时针拧一格。只要对调两根线，串口打出的正负号顺序就反过来了；把 B 线断开，程序照常启动，但再怎么拧也不会报出方向。',
            'We ran the same firmware three times, turning the dial one click clockwise and one click back. Swapping the wires reversed the signs in the serial log. With B disconnected, the program still started but never reported a direction.',
          )}</p>
          <a class="about-link" href="parts.html#files">${t('用示例固件重做这个实验', 'Repeat this experiment')} ${arrow}</a>
        </div>
        ${encoderResults(t)}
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
            '屏幕点不亮时，不用瞎猜——先看芯片有没有发出时钟，再看片选拉没拉低、总线上发了什么数据。工作台支持暂停、单步和查看寄存器，也能用<a href="signals.html#bus">逻辑分析仪</a>把整段总线通信串起来看。定位出关键触发步骤后，可以保存成<a href="review.html">可重复运行的测试用例</a>，以后改完代码直接回归。',
            'When a display stays blank, you don’t have to guess—check whether the clock is toggling, then inspect chip select and the bytes on the wire. Pause, step through instructions, inspect registers, or open the <a href="signals.html#bus">logic analyzer</a> to trace bus transactions. Once you’ve nailed down the trigger, turn it into a <a href="review.html">repeatable test</a> to guard future builds.',
          )}</p>
          <h3>${t('把“复现步骤”变成能直接跑的用例', 'Hand off a runnable repro, not a vague report')}</h3>
          <p>${t(
            '比起丢给同事一句“旋钮转反了”，一份能直接重跑的用例管用得多。上面的<a href="parts.html#check">编码器用例</a>明确记录了何时旋转、往哪边转以及预期引脚变化。用例文件本身不包含固件；把用例和接线图发给同事，对方加载同一份固件和器件模块，就能在同版本工作台里一键复现两次转动的结果。',
            'A runnable repro beats “the dial runs backwards” every time. The <a href="parts.html#check">encoder case</a> records when to turn the dial, which way and which pins should respond. The case file doesn’t include your firmware—share the case and wiring diagram, and once a teammate loads the same firmware and device module in the same workbench version, they can replay both turns with one click.',
          )}</p>
          <h3>${t('本地运行，按需扩展', 'Run locally, extend as needed')}</h3>
          <p>${t(
            '网页版仿真全程在你本地电脑执行，打开本地固件不会上传服务器，你也可以<a href="install.html#static">自己私有化部署</a>。上面的编码器是用 <a href="parts.html">Part SDK</a> 写的，逻辑分析仪用的是 <a href="tools.html">Tool SDK</a>。如果手头缺某颗外设芯片，或者想定制专属的调试面板，直接从这两个例子改起就行。',
            'The browser workbench runs entirely on your machine, so local firmware stays local, and you can also <a href="install.html#static">self-host the site</a>. The encoder above is built with the <a href="parts.html">Part SDK</a>, and the logic analyzer with the <a href="tools.html">Tool SDK</a>—both make good templates if you need a missing part or a custom debug view.',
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
            '回到前面那个旋钮：仿真能帮你立刻验证“两根线接反会怎样”，但你手里这颗编码器机械触点会抖多久、PCB 上的电磁干扰会不会导致误计数，这些物理特性还是得上实板拿示波器量。',
            'Back to that encoder: simulation tells you right away what swapped wires do. To see how long your real mechanical contacts bounce or whether board noise triggers false counts, you still need real hardware and a scope.',
          )}</p>
          <div class="actions"><a class="primary" href="../lab/?demo=f429-button-led-uart">${t('试试按键点灯', 'Try the button lab')} ${arrow}</a><a class="secondary" href="samples.html">${t('浏览全部示例', 'All examples')}</a></div>
        </div>
      </section>
    </article>`,
  );
}
