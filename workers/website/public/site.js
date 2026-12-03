document.querySelectorAll('[data-copy]').forEach(button => {
  button.addEventListener('click', async () => {
    const command = document.getElementById(button.dataset.copy).textContent;
    const status = document.getElementById('copy-status');
    try {
      await navigator.clipboard.writeText(command);
      button.textContent = '已复制';
      status.textContent = `${button.dataset.copyLabel}已复制。`;
    } catch {
      status.textContent = '复制未完成，请选中命令手动复制。';
    }
  });
});
